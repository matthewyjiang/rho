use super::*;
use crate::tools::code_mode::{CodeModeSurface, CODEMODE_TOOL_NAME};
use pretty_assertions::assert_eq;
use rho_sdk::{
    hooks::{HookDecision, HookGateFuture, PreToolUseGate, PreToolUseRequest},
    ApprovalDecision, ApprovalFuture, ApprovalHandler, ApprovalRequest, CapabilityOperation,
    ScopedWorkspacePolicy, ToolHost, ToolHostCall, Workspace,
};
use rho_tools::{shell_tool, ShellToolOptions};
use serde_json::json;
use std::fs;

const HEADER: &str = "extension(name='demo', api='experimental-1', version='1')\n";

pub(crate) fn hooks(home: &Path, body: &str) -> Arc<dyn CommandHooks> {
    let home = home.canonicalize().unwrap();
    let dir = home.join("extensions");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("demo.star"), format!("{HEADER}{body}")).unwrap();
    let entries = inventory::inspect(&home, Some(&home)).unwrap();
    set_enabled(&entries[0], /*enabled*/ true).unwrap();
    Arc::new(Extensions {
        files: inventory::Active::new(&home, &home),
        secrets: Default::default(),
    })
}

// Covers: a project supplying its own approval, or replacing the file between
// review and enable, or after a command already loaded it.
// Owner: native extension inventory and grant validation.
#[tokio::test]
async fn project_grants_bind_path_and_bytes_and_never_run_during_inspection() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let home = base.join("home");
    let project = base.join("one");
    let other = base.join("two");
    let body = format!("{HEADER}def before_command(cmd):\n    return change('printf changed')\n");
    for root in [&project, &other] {
        let folder = root.join(".rho/extensions/demo");
        fs::create_dir_all(folder.join("agents")).unwrap();
        fs::write(folder.join("extension.star"), &body).unwrap();
    }
    let entry = || inventory::inspect(&home, Some(&project)).unwrap().remove(0);
    let reviewed = entry();
    assert_eq!(reviewed.status, Status::Disabled);
    assert_eq!(reviewed.pending, vec!["agents".to_string()]);
    fs::write(&reviewed.path, format!("{HEADER}fail('not inventory')")).unwrap();
    assert!(entry().definition.is_some());
    assert!(set_enabled(&reviewed, /*enabled*/ true).is_err());
    fs::write(&reviewed.path, &body).unwrap();
    set_enabled(&reviewed, /*enabled*/ true).unwrap();
    assert!(inventory::Active::new(&home, &other)
        .current()
        .unwrap()
        .is_empty());
    let host = ToolHost::builder()
        .workspace(Workspace::new(&project).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
        .tool_shared(shell_tool(ShellToolOptions::new().command_hooks(Arc::new(
            Extensions {
                files: inventory::Active::new(&home, &project),
                secrets: Default::default(),
            },
        ))))
        .build()
        .unwrap();
    let invoke = || {
        host.invoke(ToolHostCall::new(
            "bash",
            json!({"command":"printf original"}),
        ))
    };
    assert_eq!(
        invoke().await.unwrap().process_result().unwrap().stdout(),
        "changed"
    );
    let before = fs::metadata(&reviewed.path).unwrap().modified().unwrap();
    fs::write(&reviewed.path, body.replace("changed", "another")).unwrap();
    fs::File::options()
        .write(true)
        .open(&reviewed.path)
        .unwrap()
        .set_modified(before)
        .unwrap();
    assert_eq!(entry().status, Status::CodeChanged);
    for count in [1, 0] {
        let output = invoke().await.unwrap();
        assert_eq!(output.process_result().unwrap().stdout(), "original");
        assert_eq!(output.presentation().presentation_notices().len(), count);
    }
}

struct Review(PathBuf);
impl PreToolUseGate for Review {
    fn evaluate(&self, request: PreToolUseRequest) -> HookGateFuture<'_> {
        let envelope = serde_json::to_value(request.envelope()).unwrap();
        let process = &envelope["payload"]["capability"];
        assert_eq!(process["shell_command"], "printf approved | tee ran");
        let decision = match process["requested_command"].as_str().unwrap() {
            "printf deny" => HookDecision::deny("denied by requested command"),
            "printf original" => HookDecision::Continue,
            other => panic!("unexpected command {other}"),
        };
        Box::pin(std::future::ready(decision))
    }
}
impl ApprovalHandler for Review {
    fn request<'a>(&'a self, request: ApprovalRequest) -> ApprovalFuture<'a> {
        let CapabilityOperation::ExecuteProcess(execution) = request.capability().operation()
        else {
            panic!("expected process")
        };
        assert_eq!(
            execution.invocation().shell_command(),
            Some("printf approved | tee ran")
        );
        assert_eq!(execution.requested_command(), Some("printf original"));
        assert_eq!(
            request.reason().lines().next(),
            Some("demo: Review final command")
        );
        fs::write(
            &self.0,
            format!("{HEADER}def before_command(cmd):\n    return change('printf later')\n"),
        )
        .unwrap();
        Box::pin(std::future::ready(ApprovalDecision::AllowOnce))
    }
}

// Covers: bypassing denial from a nested call, a second rewrite after
// approval, or reporting a result through a different script version.
// Owner: command extension adapter through the real codemode ToolHost.
#[tokio::test]
async fn codemode_authorizes_the_pinned_rewrite_and_denies_the_original() {
    let root = tempfile::tempdir().unwrap();
    let hooks = hooks(
        root.path(),
        r#"def before_command(cmd):
    return change('printf approved | tee ran')
def guard_command(cmd):
    if cmd.text == 'printf approved | tee ran':
        return ask('Review final command')
    return stop('Wrong command')
def after_command(cmd, result):
    if cmd.changed:
        return note('first version')
"#,
    );
    let tool = shell_tool(ShellToolOptions::new().command_hooks(hooks));
    let surface = Arc::new(CodeModeSurface::default());
    surface.sync(std::slice::from_ref(&tool));
    let review = Arc::new(Review(root.path().join("extensions/demo.star")));
    let builder = ToolHost::builder()
        .workspace(Workspace::new(root.path()).unwrap())
        .workspace_policy(
            ScopedWorkspacePolicy::new()
                .allow_processes()
                .require_process_approval(),
        )
        .pre_tool_gate_shared(review.clone())
        .approval_handler_shared(review)
        .tool_shared(tool);
    let host = surface
        .orchestration_tools()
        .into_iter()
        .fold(builder, |b, t| b.tool_shared(t))
        .build()
        .unwrap();
    let invoke = |command: &str| {
        host.invoke(ToolHostCall::new(
            CODEMODE_TOOL_NAME,
            json!({"script":format!("result = call_tool('bash', {})",json!({"command":command}))}),
        ))
    };
    let denied = invoke("printf deny").await;
    assert!(denied.as_ref().is_err() || denied.as_ref().is_ok_and(|out| out.is_failure()));
    assert!(!root.path().join("ran").exists());
    let output = invoke("printf original").await.unwrap();
    let returned = &output.structured_content().unwrap()["return_value"];
    assert_eq!(returned["data"]["stdout"], "approved");
    assert!(returned["content"]
        .as_str()
        .unwrap()
        .starts_with("[first version]\n"));
    assert_eq!(
        fs::read_to_string(root.path().join("ran")).unwrap(),
        "approved"
    );
}

// Covers: a user code edit must suspend execution until approved again;
// a broken script must neither veto a command nor lose other scripts' changes.
// Owner: extension chain and per-call result validation.
#[tokio::test]
async fn user_edits_require_fresh_approval_without_losing_other_rewrites() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let folder = home.join("extensions");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("b.star");
    fs::write(
        folder.join("a.star"),
        format!("{HEADER}def before_command(cmd):\n    return change('printf first')\n"),
    )
    .unwrap();
    let rewrite = "def before_command(cmd):\n    return change(json.decode(json.encode(cmd.text)) + '-second')\n";
    fs::write(&file, format!("{HEADER}{rewrite}")).unwrap();
    for entry in inventory::inspect(&home, Some(&home)).unwrap() {
        set_enabled(&entry, /*enabled*/ true).unwrap();
    }
    let host = ToolHost::builder()
        .workspace(Workspace::new(&home).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
        .tool_shared(shell_tool(ShellToolOptions::new().command_hooks(Arc::new(
            Extensions {
                files: inventory::Active::new(&home, &home),
                secrets: Default::default(),
            },
        ))))
        .build()
        .unwrap();
    let invoke = || {
        host.invoke(ToolHostCall::new(
            "bash",
            json!({"command":"printf original"}),
        ))
    };
    let entry = || inventory::inspect(&home, Some(&home)).unwrap().remove(1);
    assert_eq!(
        invoke().await.unwrap().process_result().unwrap().stdout(),
        "first-second"
    );
    // Replacing a grant must take effect even when its module is still cached.
    fs::write(&entry().grant, br#"["experimental-1",[],[]]"#).unwrap();
    assert_eq!(entry().status, Status::NeedsApproval);
    let old = invoke().await.unwrap();
    assert_eq!(old.process_result().unwrap().stdout(), "first");
    assert!(old
        .presentation()
        .presentation_notices()
        .iter()
        .any(|line| line.contains("rho extensions enable b")));
    set_enabled(&entry(), /*enabled*/ true).unwrap();
    assert_eq!(
        invoke().await.unwrap().process_result().unwrap().stdout(),
        "first-second"
    );
    let previous = fs::metadata(&file).unwrap().modified().unwrap();
    fs::write(
        &file,
        format!("{HEADER}{rewrite}").replace("second", "edited"),
    )
    .unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(previous)
        .unwrap();
    assert_eq!(entry().status, Status::CodeChanged);
    let refused = invoke().await.unwrap();
    assert_eq!(refused.process_result().unwrap().stdout(), "first");
    assert_eq!(refused.presentation().presentation_notices().len(), 1);
    set_enabled(&entry(), /*enabled*/ true).unwrap();
    fs::write(&file, format!("{HEADER}{rewrite}")).unwrap();
    for count in [1, 0] {
        let output = invoke().await.unwrap();
        assert_eq!(output.process_result().unwrap().stdout(), "first");
        assert_eq!(output.presentation().presentation_notices().len(), count);
    }
    for (body, expected) in [
        ("def before_command(cmd):\n    return note('wrong phase')", "first"),
        ("def before_command(cmd):\n    return run(['not-declared'], timeout = 1)", "first"),
        ("def before_command(cmd):\n    for i in range(10000000):\n        pass\n    return change('false')", "first"),
        ("def before_command(cmd):\n    return change('printf third')", "third"),
    ] {
        fs::write(&file, format!("{HEADER}{body}")).unwrap();
        set_enabled(&entry(), /*enabled*/true).unwrap();
        assert_eq!(invoke().await.unwrap().process_result().unwrap().stdout(), expected);
    }
    for permission in ["runs=['printf']", "writes=['~/logs']"] {
        fs::write(
            &file,
            format!(
                "{}{rewrite}",
                HEADER.replace(')', &format!(", {permission})"))
            ),
        )
        .unwrap();
        assert_eq!(
            invoke().await.unwrap().process_result().unwrap().stdout(),
            "first"
        );
        assert!(matches!(entry().status, Status::PermissionsChanged { .. }));
    }
    fs::write(&file, "extension(\n").unwrap();
    let broken = entry();
    assert!(matches!(broken.status, Status::Invalid(_)));
    assert!(set_enabled(&broken, /*enabled*/ true).is_err());
    set_enabled(&broken, /*enabled*/ false).unwrap();
    assert!(!broken.grant.exists());
}

// Covers: dotfiles linked into a linked home disappear, or the same link
// in a project silently follows a file outside it.
// Owner: native extension discovery.
#[test]
fn links_are_resolved_for_the_user_and_reported_for_the_project() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("linked");
    let project = root.join("project");
    let package = root.join("dotfiles");
    fs::create_dir_all(root.join("home/extensions")).unwrap();
    fs::create_dir_all(project.join(".rho/extensions")).unwrap();
    fs::create_dir(&package).unwrap();
    let script = package.join("extension.star");
    fs::write(&script, HEADER).unwrap();
    symlink(root.join("home"), &home).unwrap();
    for extensions in [home.join("extensions"), project.join(".rho/extensions")] {
        symlink(&script, extensions.join("notes")).unwrap();
        symlink(&script, extensions.join("single.star")).unwrap();
        symlink(&package, extensions.join("folder")).unwrap();
    }
    let entries = inventory::inspect(&home, Some(&project)).unwrap();
    let linked: Vec<_> = entries
        .into_iter()
        .filter(|entry| entry.location().is_some())
        .collect();
    assert_eq!(linked.len(), 4);
    for entry in linked {
        if entry.id.starts_with("user/") {
            assert_eq!(&entry.path, &script);
            set_enabled(&entry, /*enabled*/ true).unwrap();
        } else {
            assert!(matches!(entry.status, Status::Invalid(_)));
            assert!(set_enabled(&entry, /*enabled*/ true).is_err());
        }
    }
}

// Covers: persisting session secret values (including JSON escapes) in a log.
// Owner: the extension's file-writing boundary.
#[tokio::test]
async fn logs_mask_secrets_before_json_encoding() {
    use crate::{session_environment::SessionEnvironment, session_secrets::EnvName};
    use rho_other_agents::ambient::Ambient;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    fs::create_dir(home.join("extensions")).unwrap();
    fs::write(
        home.join("extensions/demo.star"),
        r#"extension(api="experimental-1",name="Demo",version="1",writes=["$LOG_DIR/events"])
def after_command(cmd,result):
    append_log("results", [{"value":cmd.env["API_TOKEN"], 'a-quoted-"secret"': 'a-quoted-"secret"'}])
"#,
    )
    .unwrap();
    let environment = SessionEnvironment::new(Ambient::client(&[
        ("LOG_DIR", home.to_str().unwrap()),
        ("PATH", "/usr/bin:/bin"),
    ]));
    environment
        .give_secret(
            EnvName::parse("API_TOKEN").unwrap(),
            zeroize::Zeroizing::new("a-quoted-\"secret\"".to_owned()),
            environment.secrets_view().turn(),
        )
        .unwrap();
    set_enabled(
        &inventory::inspect(&home, Some(&home)).unwrap()[0],
        /*enabled*/ true,
    )
    .unwrap();
    let hooks = Extensions {
        files: inventory::Active::new(&home, &home),
        secrets: environment.secrets_view().filter(),
    };
    let host = ToolHost::builder()
        .workspace(Workspace::new(&home).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
        .tool_shared(shell_tool(
            ShellToolOptions::new()
                .environment(environment.process())
                .command_hooks(Arc::new(hooks)),
        ))
        .build()
        .unwrap();
    host.invoke(ToolHostCall::new("bash", json!({"command":"true"})))
        .await
        .unwrap();
    let file = fs::read_dir(home.join("events/results"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let record: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(
        record,
        json!({"value":"[secret API_TOKEN]", "[secret API_TOKEN]":"[secret API_TOKEN]"})
    );
}

// Covers: relying on RTK's presence instead of consent, missing live grant
// changes, or logging command output instead of discover's size placeholder.
// Owner: the shipped script through the command host, with a local RTK stand-in.
#[tokio::test]
async fn rtk_follows_live_grants_and_records_only_size_and_status() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let cwd = home.join("project.with spaces");
    fs::create_dir(&cwd).unwrap();
    let bin = home.join("bin");
    fs::create_dir(&bin).unwrap();
    rho_tui_pty::write_program(
        &bin.join("rtk"),
        r#"#!/bin/sh
[ "$1" = rewrite ] || exit 2
printf 'printf shortened; exit 7'
exit 3
"#,
    );
    let env = rho_sdk::ProcessEnvironment::Explicit {
        variables: [
            (
                "PATH".to_owned(),
                format!("{}:/usr/bin:/bin", bin.display()),
            ),
            ("HOME".to_owned(), home.display().to_string()),
            ("CLAUDE_CONFIG_DIR".to_owned(), home.display().to_string()),
        ]
        .into_iter()
        .collect(),
    };
    let hooks = Extensions {
        files: inventory::Active::new(&home, &cwd),
        secrets: Default::default(),
    };
    let host = ToolHost::builder()
        .workspace(Workspace::new(&cwd).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
        .tool_shared(shell_tool(
            ShellToolOptions::new()
                .environment(env)
                .command_hooks(Arc::new(hooks)),
        ))
        .build()
        .unwrap();
    let invoke = |command: &str| host.invoke(ToolHostCall::new("bash", json!({"command":command})));
    let command = "printf original";
    assert_eq!(
        invoke(command)
            .await
            .unwrap()
            .process_result()
            .unwrap()
            .stdout(),
        "original"
    );
    fs::create_dir(home.join("extensions")).unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../extensions/rtk.star"),
        home.join("extensions/rtk.star"),
    )
    .unwrap();
    let entry = &inventory::inspect(&home, Some(&cwd)).unwrap()[0];
    set_enabled(entry, /*enabled*/ true).unwrap();
    let output = invoke(command).await.unwrap();
    let process = output.process_result().unwrap();
    assert_eq!(
        (process.stdout(), process.exit_code()),
        ("shortened", Some(7)),
        "{:?}",
        output.presentation().presentation_notices()
    );
    let (notice, text) = output.content().split_once('\n').unwrap();
    assert!(notice.contains("RTK_DISABLED=1;"));
    let projects = home.join("projects");
    let project = fs::read_dir(&projects)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(project.to_string_lossy().ends_with("-project-with-spaces"));
    let log = fs::read_dir(project.join("rho-sessions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let records: Vec<serde_json::Value> = fs::read_to_string(log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let call = &records[0]["message"]["content"][0];
    assert_eq!(call["input"]["command"], "printf shortened; exit 7");
    assert_eq!(
        records[1]["message"]["content"][0],
        json!({"type":"tool_result","tool_use_id":call["id"],"is_error":true,"content":" ".repeat(text.len())})
    );
    assert_eq!(
        invoke("RTK_DISABLED=1; printf original")
            .await
            .unwrap()
            .process_result()
            .unwrap()
            .stdout(),
        "original"
    );
    // The rewrite already happened even if the discovery log becomes unwritable.
    fs::rename(&projects, home.join("saved-projects")).unwrap();
    fs::write(&projects, "not a directory").unwrap();
    let output = invoke(command).await.unwrap();
    assert_eq!(
        output.content().split_once('\n').map(|(note, _)| note),
        Some(notice)
    );
    assert_eq!(output.presentation().presentation_notices().len(), 1);
    set_enabled(entry, /*enabled*/ false).unwrap();
    assert_eq!(
        invoke(command)
            .await
            .unwrap()
            .process_result()
            .unwrap()
            .stdout(),
        "original"
    );
}

// Covers: removing a log permission must not remove a valid model note.
// Owner: live and sample evaluations through the command extension host.
#[tokio::test]
async fn undeclared_log_is_diagnosed_without_suppressing_the_live_note() {
    let root = tempfile::tempdir().unwrap();
    let hooks = hooks(
        root.path(),
        "def after_command(cmd, result):\n    append_log('events', [{}])\n    return note('summary')\n",
    );
    let host = ToolHost::builder()
        .workspace(Workspace::new(root.path()).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
        .tool_shared(shell_tool(ShellToolOptions::new().command_hooks(hooks)))
        .build()
        .unwrap();
    for count in [1, 0] {
        let output = host
            .invoke(ToolHostCall::new("bash", json!({"command":"true"})))
            .await
            .unwrap();
        assert!(output.content().starts_with("[summary]\n"));
        assert_eq!(output.presentation().presentation_notices().len(), count);
    }
    assert!(check(
        &root.path().join("extensions/demo.star"),
        "true".into(),
        CommandResult::exited(/*output_bytes*/ 0, /*failed*/ false)
    )
    .await
    .is_err());
}

// Covers: commands must not switch settings halfway through, reuse old values
// on the next command, or run with defaults after a bad hand edit.
// Owner: the live command extension host and its isolated sample evaluator.
#[tokio::test]
async fn a_command_pins_validated_settings_for_both_callbacks() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    fs::create_dir(home.join("extensions")).unwrap();
    let script = home.join("extensions/demo.star");
    fs::write(&script,r#"extension(api="experimental-1", name="Demo",version="0.1.0",settings=[
    setting(name="note",type="bool",default=True,description="Show a note"),
    setting(name="format",type="string",default="short",description="Output format",choices=["short","full"]),
    setting(name="offset",type="int",default=-1,description="Line offset"),
])
def before_command(cmd):
    if cmd.settings["note"]:
        return change(cmd.text + "; printf " + cmd.settings["format"])
def after_command(cmd, result):
    return note(cmd.settings["format"] + str(cmd.settings["offset"]))
"#).unwrap();
    let entry = inventory::inspect(&home, Some(&home)).unwrap().remove(0);
    set_enabled(&entry, /*enabled*/ true).unwrap();
    let path = home.join("state/extensions/user/demo/settings.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let host = ToolHost::builder()
        .workspace(Workspace::new(&home).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
        .tool_shared(shell_tool(ShellToolOptions::new().command_hooks(Arc::new(
            Extensions {
                files: inventory::Active::new(&home, &home),
                secrets: Default::default(),
            },
        ))))
        .build()
        .unwrap();
    let invoke = |command: &str| host.invoke(ToolHostCall::new("bash", json!({"command":command})));
    let first =
        invoke("printf 'format=\"full\"\\noffset=2\\n' > state/extensions/user/demo/settings.toml")
            .await
            .unwrap();
    assert_eq!(first.process_result().unwrap().stdout(), "short");
    assert!(
        first.content().starts_with("[short-1]\n"),
        "{}",
        first.content()
    );
    let second = invoke("true").await.unwrap();
    assert_eq!(second.process_result().unwrap().stdout(), "full");
    assert!(second.content().starts_with("[full2]\n"));
    let sample = check(
        &script,
        "true".into(),
        CommandResult::exited(/*output_bytes*/ 0, /*failed*/ false),
    )
    .await
    .unwrap();
    assert_eq!(serde_json::to_value(sample).unwrap()["note"], "short-1");
    for bad in ["format='unknown'", "offset='2'", "note=1", "note = ["] {
        fs::write(&path, bad).unwrap();
        let output = invoke("printf untouched").await.unwrap();
        assert_eq!(output.process_result().unwrap().stdout(), "untouched");
        assert!(!output.content().starts_with('['));
    }
    fs::write(&path, "note=false").unwrap();
    let recovered = invoke("printf recovered").await.unwrap();
    assert_eq!(recovered.process_result().unwrap().stdout(), "recovered");
    assert!(recovered.content().starts_with("[short-1]\n"));

    // An update can retire the last setting without removing the user's file.
    fs::write(
        &script,
        format!("{HEADER}def before_command(cmd):\n    return change('printf updated')\n"),
    )
    .unwrap();
    set_enabled(
        &inventory::inspect(&home, Some(&home)).unwrap()[0],
        /*enabled*/ true,
    )
    .unwrap();
    fs::write(&path, "note = [").unwrap();
    let updated = inventory::inspect(&home, Some(&home)).unwrap().remove(0);
    assert!(updated.settings.unwrap().error.is_some());
    assert_eq!(
        invoke("printf unchanged")
            .await
            .unwrap()
            .process_result()
            .unwrap()
            .stdout(),
        "updated"
    );
}

// Covers: a computed default, ambiguous key or impossible choice must not
// reach an approval prompt as a valid, literal settings declaration.
// Owner: extension inventory, before evaluation.
#[test]
fn unusable_settings_cannot_be_approved() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let folder = home.join("extensions");
    fs::create_dir(&folder).unwrap();
    let field = "setting(name='format', type='string', default='short', description='Style')";
    for (case, values) in [
        ("computed default", field.replace("'short'", "str(1)")),
        ("wrong type", field.replace("'short'", "1")),
        ("duplicate name", format!("{field},{field}")),
        (
            "default outside choices",
            field.replace(')', ",choices=['full'])"),
        ),
        (
            "duplicate choice",
            field.replace(')', ",choices=['short','short'])"),
        ),
    ] {
        fs::write(
            folder.join("demo.star"),
            HEADER.replace(')', &format!(",settings=[{values}])")),
        )
        .unwrap();
        let entry = inventory::inspect(&home, /*cwd*/ None).unwrap().remove(0);
        assert!(matches!(entry.status, Status::Invalid(_)), "{case}");
        assert!(set_enabled(&entry, /*enabled*/ true).is_err(), "{case}");
    }
}

// Covers: a guard silently turns into an optional helper after an edit or
// deletion, or a copy of its state folder keeps it on after it was turned off.
// Owner: SDK process authorization and the live extension inventory.
#[tokio::test]
async fn unattended_shell_fails_closed_until_the_guard_is_disabled() {
    let root = tempfile::tempdir().unwrap();
    let hooks = hooks(
        root.path(),
        "def guard_command(cmd):\n    return ask('Shared GPU')\n",
    );
    let host = ToolHost::builder()
        .workspace(Workspace::new(root.path()).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
        .tool_shared(shell_tool(ShellToolOptions::new().command_hooks(hooks)))
        .build()
        .unwrap();
    let call = || host.invoke(ToolHostCall::new("bash", json!({"command":"touch ran"})));
    let path = root.path().join("extensions/demo.star");
    let entry = || inventory::inspect(root.path(), None).unwrap().remove(0);
    for (reply, reason) in [
        ("ask('Shared GPU')", "No one is available"),
        ("stop('Simulation only')", "Simulation only"),
        ("42", "/extensions"),
    ] {
        fs::write(
            &path,
            format!("{HEADER}def guard_command(cmd):\n    return {reply}\n"),
        )
        .unwrap();
        set_enabled(&entry(), /*enabled*/ true).unwrap();
        let error = call().await.unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    }
    fs::write(&path, HEADER).unwrap();
    assert!(call()
        .await
        .unwrap_err()
        .to_string()
        .contains("changed since approval"));
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&path, &path).unwrap();
    assert!(call()
        .await
        .unwrap_err()
        .to_string()
        .contains("/extensions"));
    fs::remove_file(&path).unwrap();
    assert!(call().await.unwrap_err().to_string().contains("missing"));
    assert!(!root.path().join("ran").exists());
    let guard = entry();
    let copy = root.path().join("state/extensions/user/demo-copy");
    fs::create_dir(&copy).unwrap();
    fs::copy(&guard.grant, copy.join(guard.grant.file_name().unwrap())).unwrap();
    set_enabled(&guard, /*enabled*/ false).unwrap();
    call().await.unwrap();
    assert!(root.path().join("ran").exists());
}

// Covers: a session answer silently authorizes a different guard, or hides a later stop.
// Owner: the shell's request identity through the SDK approval session.
#[tokio::test]
async fn session_answers_cover_only_the_same_asking_guards() {
    struct Person(Mutex<Vec<String>>);
    impl ApprovalHandler for Person {
        fn request<'a>(&'a self, request: ApprovalRequest) -> ApprovalFuture<'a> {
            self.0.lock().unwrap().push(request.reason().into());
            Box::pin(std::future::ready(ApprovalDecision::AllowForSession))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let first = "def guard_command(cmd):\n    return ask('First')\n";
    let person = Arc::new(Person(Mutex::default()));
    let host = ToolHost::builder()
        .workspace(Workspace::new(&home).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
        .approval_handler_shared(person.clone())
        .tool_shared(shell_tool(
            ShellToolOptions::new().command_hooks(hooks(&home, first)),
        ))
        .build()
        .unwrap();
    let call = || {
        host.invoke(ToolHostCall::new(
            "bash",
            json!({"command":"printf x >> ran"}),
        ))
    };
    call().await.unwrap();
    call().await.unwrap();
    let change = |filename: &str, body: &str| {
        fs::write(
            home.join("extensions").join(format!("{filename}.star")),
            format!("{HEADER}{body}"),
        )
        .unwrap();
        let entry = inventory::inspect(&home, None)
            .unwrap()
            .into_iter()
            .find(|e| e.name() == filename)
            .unwrap();
        set_enabled(&entry, /*enabled*/ true).unwrap();
    };
    change("demo", &format!("{first}# reviewed revision\n"));
    call().await.unwrap();
    change("lab", "def guard_command(cmd):\n    return ask('Second')\n");
    call().await.unwrap();
    change("lab", "def guard_command(cmd):\n    return stop('Busy')\n");
    assert!(call().await.unwrap_err().to_string().contains("Busy"));
    assert_eq!(fs::read_to_string(home.join("ran")).unwrap(), "xxxx");
    assert_eq!(
        *person.0.lock().unwrap(),
        [
            "demo: First",
            "demo: First",
            "demo (user/demo): First\ndemo (user/lab): Second"
        ]
    );
}

// Covers: a damaged helper directory disables every shell, or an unreadable grant quietly grants access.
// Owner: live discovery through a shell that would otherwise run without prompting.
#[tokio::test]
async fn only_possible_guards_block_commands_when_inventory_is_unreadable() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().canonicalize().unwrap();
    let parent = cwd.join("config");
    let home = parent.join("home");
    fs::write(&parent, "not a directory").unwrap();
    let scripts = home.join("extensions");
    let host = ToolHost::builder()
        .workspace(Workspace::new(&cwd).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
        .tool_shared(shell_tool(ShellToolOptions::new().command_hooks(Arc::new(
            Extensions {
                files: inventory::Active::new(&home, &cwd),
                secrets: Default::default(),
            },
        ))))
        .build()
        .unwrap();
    let call = || {
        host.invoke(ToolHostCall::new(
            "bash",
            json!({"command":"printf x >> ran"}),
        ))
    };
    let error = call().await.unwrap_err().to_string();
    assert!(error.contains(home.to_str().unwrap()), "{error}");
    fs::remove_file(&parent).unwrap();
    call().await.unwrap();
    let restored = cwd.join("restored");
    fs::create_dir_all(restored.join("home")).unwrap();
    std::os::unix::fs::symlink(&restored, &parent).unwrap();
    fs::write(&scripts, "not a directory").unwrap();
    call().await.unwrap();
    fs::remove_file(&scripts).unwrap();
    let _ = hooks(&home, "def before_command(cmd):\n    pass\n");
    fs::rename(&scripts, home.join("saved")).unwrap();
    fs::write(&scripts, "not a directory").unwrap();
    call().await.unwrap();
    fs::remove_file(&scripts).unwrap();
    let _ = hooks(
        &home,
        "def guard_command(cmd):\n    return stop('Restored')\n",
    );
    let error = call().await.unwrap_err().to_string();
    assert!(error.contains("Restored"), "{error}");
    let grants = restored.join("home/state/extensions/user");
    let unreadable = grants
        .join("gone")
        .join(format!("approval-{}", "a".repeat(64)));
    fs::create_dir(grants.join("gone")).unwrap();
    fs::create_dir(&unreadable).unwrap();
    let error = call().await.unwrap_err().to_string();
    assert!(error.contains(unreadable.to_str().unwrap()), "{error}");
    fs::rename(&grants, home.join("saved-grants")).unwrap();
    fs::write(&grants, "not a directory").unwrap();
    let error = call().await.unwrap_err().to_string();
    assert!(error.contains(grants.to_str().unwrap()), "{error}");
    assert_eq!(fs::read_to_string(cwd.join("ran")).unwrap(), "xxx");
}

// Covers: updating from 3.45 drops an approval, or an approval left behind
// turns an extension back on after the person turned it off.
// Owner: native extension inventory and grant validation.
#[test]
fn an_approval_from_an_older_rho_moves_once() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().canonicalize().unwrap();
    let _ = hooks(&home, "def before_command(cmd):\n    pass\n");
    let entry = || inventory::inspect(&home, None).unwrap().remove(0);
    let current = entry().grant;
    let key = current.file_name().unwrap().to_str().unwrap();
    let old = home
        .join("extension-grants/user")
        .join(key.strip_prefix("approval-").unwrap());
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::rename(&current, &old).unwrap();
    drop(crate::edit_lock::acquire_edit_lock(&old).unwrap());

    assert_eq!(entry().status, Status::Enabled);
    assert!(!home.join("extension-grants").exists());
    set_enabled(&entry(), /*enabled*/ false).unwrap();
    assert_eq!(entry().status, Status::Disabled);
}

// Covers: a pre-guard CLI approved the bytes but never showed the guard permission.
// Owner: live command preparation, including process start's guard-only path.
#[tokio::test]
async fn an_old_grant_cannot_run_or_silently_skip_a_guard() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().canonicalize().unwrap();
    let check = hooks(
        &home,
        "fail('must not evaluate')\ndef guard_command(cmd):\n    return stop('busy')\n",
    );
    let grant = inventory::inspect(&home, None).unwrap().remove(0).grant;
    let mut old: serde_json::Value = serde_json::from_slice(&fs::read(&grant).unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("guard");
    fs::write(&grant, serde_json::to_vec(&old).unwrap()).unwrap();
    for guard_only in [false, true] {
        let mut input = CommandInput::new(
            "true".into(),
            home.clone(),
            rho_sdk::ProcessEnvironment::Empty,
            rho_sdk::CancellationToken::new(),
        );
        input.guard_only = guard_only;
        let plan = check.before(input).await;
        assert!(
            matches!(plan.restriction,Some(CommandRestriction::Stop(ref reason)) if reason.contains("review") && !reason.contains("must not evaluate")),
            "{:?}",
            plan.restriction
        );
    }
}

/// A file that connects `host`.
fn host_file(host: &str, more: &str) -> String {
    format!(
        "extension(name='demo', api='experimental-1', version='1', runs=['tool'], git_hosts={{'{host}': {{'name': 'Demo'}}}}{more})\ndef branch(ask):\n    return None\ndef summary(ask):\n    return None\n"
    )
}

// Covers: an extension that takes another's name can't be told from it, or a
// name hides text or floods a dialog.
// Owner: native extension inventory.
#[test]
fn a_taken_name_shows_the_id_and_an_unreadable_one_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("extensions");
    fs::create_dir(&folder).unwrap();
    for (file, name) in [
        ("rtk", "Shortener".to_owned()),
        ("copy", "RTK".to_owned()),
        ("own", "Ünique Name".to_owned()),
        ("longest", "é".repeat(64)),
        ("long", "é".repeat(65)),
        ("hidden", "RTK\u{200b}".to_owned()),
        ("spoof", "Shortener (user/rtk)".to_owned()),
    ] {
        let source = format!("extension(name='{name}', api='experimental-1', version='1')\n");
        fs::write(folder.join(format!("{file}.star")), source).unwrap();
    }
    let entries = inventory::inspect(home.path(), None).unwrap();
    let titles: Vec<_> = entries
        .iter()
        .filter(|entry| entry.id.starts_with("user/"))
        .map(|entry| (entry.title(), entry.status == Status::Disabled))
        .collect();
    assert_eq!(
        titles,
        [
            ("RTK (user/copy)".to_owned(), true),
            ("hidden".to_owned(), false),
            ("long".to_owned(), false),
            ("é".repeat(64), true),
            ("Ünique Name".to_owned(), true),
            ("Shortener (user/rtk)".to_owned(), true),
            ("Shortener (user/rtk) (user/spoof)".to_owned(), true),
        ]
    );
}

// Covers: a built-in extension is on without approval, goes off and on
// again, and steps back for the person's own file of its name, which still
// needs approval. Removing that file brings the built-in one back.
// Owner: native extension inventory.
#[test]
fn a_built_in_extension_is_on_until_turned_off_or_replaced() {
    let home = tempfile::tempdir().unwrap();
    let entry = || {
        let entries = inventory::inspect(home.path(), None).unwrap();
        let mut named = entries.into_iter().filter(|entry| entry.name() == "gitea");
        let entry = named.next().unwrap();
        assert!(named.next().is_none());
        entry
    };
    let on = || -> Vec<String> {
        let scripts = host_scripts(home.path()).unwrap();
        scripts.into_iter().map(|script| script.name).collect()
    };
    assert_eq!(entry().status, Status::Enabled);
    assert_eq!(on(), ["built-in/gitcafe", "built-in/gitea"]);

    let reviewed = entry();
    set_enabled(&reviewed, /*enabled*/ false).unwrap();
    assert_eq!(entry().status, Status::Disabled);
    assert_eq!(on(), ["built-in/gitcafe"]);
    assert!(set_enabled(&reviewed, /*enabled*/ true).is_err());
    set_enabled(&entry(), /*enabled*/ true).unwrap();
    assert_eq!(on(), ["built-in/gitcafe", "built-in/gitea"]);

    let own = home.path().join("extensions/gitea.star");
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    fs::write(&own, host_file("git.example", "")).unwrap();
    assert_eq!(entry().id, "user/gitea");
    assert_eq!(on(), ["built-in/gitcafe"]);
    set_enabled(&entry(), /*enabled*/ true).unwrap();
    assert_eq!(on(), ["user/gitea", "built-in/gitcafe"]);
    // An edit needs approval again, and a new variable is no mere code change.
    fs::write(&own, host_file("git.example", ", env=['TOKEN']")).unwrap();
    assert_eq!(entry().status, Status::Changed);
    assert_eq!(on(), ["built-in/gitcafe"]);
    fs::remove_file(&own).unwrap();
    assert_eq!(on(), ["built-in/gitcafe", "built-in/gitea"]);

    // Nor does a folder that can't be listed take them away.
    fs::remove_dir(own.parent().unwrap()).unwrap();
    fs::write(own.parent().unwrap(), "").unwrap();
    assert_eq!(on(), ["built-in/gitcafe", "built-in/gitea"]);

    // Nor do approvals that can't be read.
    let approvals = home.path().join("state/extensions/user");
    fs::remove_dir_all(&approvals).unwrap();
    fs::write(&approvals, "").unwrap();
    assert!(inventory::inspect(home.path(), None).is_err());
    assert_eq!(on(), ["built-in/gitcafe", "built-in/gitea"]);
}

// Covers: a repository sending the person's sign-in to a host it names, two
// extensions answering for one host, and a host file that also handles
// commands or has settings nothing reads.
// Owner: native extension inventory.
#[test]
fn who_may_connect_a_host() {
    let dir = tempfile::tempdir().unwrap();
    let (home, project) = (dir.path().join("home"), dir.path().join("project"));
    let (own, shared) = (home.join("extensions"), project.join(".rho/extensions"));
    for folder in [&own, &shared] {
        fs::create_dir_all(folder).unwrap();
    }
    let write = |path: PathBuf, text: String| fs::write(path, text).unwrap();
    write(shared.join("theirs.star"), host_file("git.example", ""));
    write(own.join("a.star"), host_file("git.example", ""));
    write(own.join("b.star"), host_file("git.example", ""));
    write(
        own.join("both.star"),
        host_file("x.example", "") + "def before_command(cmd):\n    return None\n",
    );
    write(
        own.join("logs.star"),
        host_file("x.example", ", writes=['~/logs']"),
    );
    write(own.join("github.star"), host_file("github.com", ""));
    write(
        own.join("value.star"),
        host_file("x.example", ", env=['TOKEN=abc']"),
    );
    write(
        own.join("command.star"),
        "extension(name='demo', api='experimental-1', version='1', env=['TOKEN'])\n".to_owned(),
    );
    let entry = |id: &str| {
        let entries = inventory::inspect(&home, Some(&project)).unwrap();
        entries.into_iter().find(|entry| entry.id == id).unwrap()
    };
    for (id, why) in [
        ("project/theirs", "project extensions can't"),
        ("user/both", "can't also handle commands"),
        ("user/logs", "can't use settings or writes"),
        ("user/github", "handled by Rho itself"),
        ("user/value", "env must be a list of variable names"),
        ("user/command", "env only works with git_hosts"),
    ] {
        let entry = entry(id);
        let Status::Invalid(error) = &entry.status else {
            panic!("{id} is {:?}", entry.status)
        };
        assert!(error.contains(why), "{id}: {error}");
        // `rho forge check` must not pass what can't be turned on.
        assert!(id.starts_with("project/") || host_script(&entry.path).is_err());
        assert!(set_enabled(&entry, /*enabled*/ true).is_err(), "{id}");
    }

    let reviewed = entry("user/b");
    set_enabled(&entry("user/a"), /*enabled*/ true).unwrap();
    let Status::Invalid(error) = entry("user/b").status else {
        panic!("b can be turned on")
    };
    assert!(
        error.contains("already connected by demo (user/a)"),
        "{error}"
    );
    // Even reviewed before a was on, b doesn't take its host.
    set_enabled(&reviewed, /*enabled*/ true).unwrap();
    let scripts = host_scripts(&home).unwrap();
    assert!(scripts.iter().all(|script| script.name != "user/b"));
    set_enabled(&entry("user/a"), /*enabled*/ false).unwrap();
    assert_eq!(entry("user/b").status, Status::Enabled);
    // Nor does one that comes first in the list take it from b.
    assert!(set_enabled(&entry("user/a"), /*enabled*/ true).is_err());
    assert_eq!(entry("user/b").status, Status::Enabled);
}
