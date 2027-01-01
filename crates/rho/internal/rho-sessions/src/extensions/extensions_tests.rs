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

const HEADER: &str = "extension(name='demo', api='experimental-1', version='1')\n";

pub(crate) fn hooks(home: &Path, body: &str) -> Arc<dyn CommandHooks> {
    let home = home.canonicalize().unwrap();
    let dir = home.join("extensions");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("demo.star"), format!("{HEADER}{body}")).unwrap();
    let entries = inventory::inspect(&home, &home).unwrap();
    set_enabled(&entries[0], /*enabled*/ true).unwrap();
    Arc::new(Extensions(inventory::active(&home, &home).unwrap()))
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
    let entry = || inventory::inspect(&home, &project).unwrap().remove(0);
    let reviewed = entry();
    assert_eq!(reviewed.status, Status::Disabled);
    assert_eq!(reviewed.pending, vec!["agents".to_string()]);
    fs::write(&reviewed.path, format!("{HEADER}fail('not inventory')")).unwrap();
    assert!(entry().definition.is_some());
    assert!(set_enabled(&reviewed, /*enabled*/ true).is_err());
    fs::write(&reviewed.path, &body).unwrap();
    set_enabled(&reviewed, /*enabled*/ true).unwrap();
    assert!(inventory::active(&home, &other).unwrap().is_empty());
    let host = ToolHost::builder()
        .workspace(Workspace::new(&project).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
        .tool_shared(shell_tool(ShellToolOptions::new().command_hooks(Arc::new(
            Extensions(inventory::active(&home, &project).unwrap()),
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
    assert_eq!(entry().status, Status::Changed);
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
    let hooks=hooks(root.path(),"def before_command(cmd):\n    return change('printf approved | tee ran')\ndef after_command(cmd, result):\n    if cmd.changed:\n        return note('first version')\n");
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

// Covers: a user code edit needs no restart, but it cannot add authority;
// a broken script must neither veto a command nor lose other scripts' changes.
// Owner: extension chain and per-call result validation.
#[tokio::test]
async fn user_reload_preserves_the_last_valid_command_not_stale_authority() {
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
    let rewrite = "def before_command(cmd):\n    return change(cmd.text + '-second')\n";
    fs::write(&file, format!("{HEADER}{rewrite}")).unwrap();
    for entry in inventory::inspect(&home, &home).unwrap() {
        set_enabled(&entry, /*enabled*/ true).unwrap();
    }
    let host = ToolHost::builder()
        .workspace(Workspace::new(&home).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_processes())
        .tool_shared(shell_tool(ShellToolOptions::new().command_hooks(Arc::new(
            Extensions(inventory::active(&home, &home).unwrap()),
        ))))
        .build()
        .unwrap();
    let invoke = || {
        host.invoke(ToolHostCall::new(
            "bash",
            json!({"command":"printf original"}),
        ))
    };
    for (body,expected) in [
        (rewrite,"first-second"),
        ("def before_command(cmd):\n    return note('wrong phase')", "first"),
        ("def before_command(cmd):\n    return run(['not-declared'], timeout = 1)", "first"),
        ("def before_command(cmd):\n    for i in range(10000000):\n        pass\n    return change('false')", "first"),
        ("def before_command(cmd):\n    return change('printf third')", "third"),
    ]{
        fs::write(&file,format!("{HEADER}{body}")).unwrap();
        assert_eq!(invoke().await.unwrap().process_result().unwrap().stdout(),expected);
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
        assert_eq!(
            inventory::inspect(&home, &home).unwrap()[1].status,
            Status::Changed
        );
    }
}
