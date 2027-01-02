#[path = "daemon_extension_installs.rs"]
mod installs;

use super::sessions::{settled, settled_job, Sandbox};
use pretty_assertions::assert_eq;
use serde_json::json;
use std::fs;

// Covers: an extension the CLI approved is missing from a headless run or
// delegated session, or an unapproved project update silently runs there.
// Owner: session assembly through the isolated CLI and daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_extension_applies_to_run_and_delegation_until_its_contents_change() {
    let sandbox = Sandbox::new();
    let package = sandbox.workspace.join(".rho/extensions/demo");
    fs::create_dir_all(&package).unwrap();
    let file = package.join("extension.star");
    let script = r#"extension(api = "experimental-1", name = "Demo", version = "1", runs = ["printf"])

def before_command(cmd):
    if cmd.text == "printf original > answer":
        output = run(["printf", "printf changed > answer"], timeout = 2)
        return change(output.out)
"#;
    fs::write(&file, script).unwrap();
    let cli = |args: &[&str]| {
        let output = sandbox.rho("tool-call").args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    let command =
        json!({"id":"shell", "name":"bash", "arguments":{"command":"printf original > answer"}});
    let answer = sandbox.workspace.join("answer");
    cli(&["extensions", "enable", "demo", "--yes"]);
    cli(&["run", &command.to_string()]);
    assert_eq!(fs::read_to_string(&answer).unwrap(), "changed");
    fs::remove_file(&answer).unwrap();

    let guard = package.with_file_name("bench.star");
    fs::write(&guard, "extension(api='experimental-1',name='Bench',version='1')\ndef guard_command(cmd):\n    return ask('Reserve the bench')\n").unwrap();
    cli(&["extensions", "enable", "bench", "--yes"]);
    cli(&["run", &command.to_string()]);
    assert!(!answer.exists(), "unattended guard ran the command");
    cli(&["extensions", "disable", "bench"]);

    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let delegate = json!({"id":"delegate", "name":"agent", "arguments":{"agent_id":"default", "prompt": command.to_string()}});
    sandbox.prompt_tool_call(&client, &session, &delegate).await;
    let parent = settled_job(&sandbox, &client, &session).await;
    settled(&sandbox, &client, |job| {
        job.parent.as_ref() == Some(&parent.id)
    })
    .await;
    assert_eq!(fs::read_to_string(&answer).unwrap(), "changed");

    fs::write(&file, script.replace("changed", "unapproved")).unwrap();
    cli(&["run", &command.to_string()]);
    assert_eq!(fs::read_to_string(&answer).unwrap(), "original");
}

// Covers: checking a script must neither execute a sample or its helper nor
// append a log. Owner: the CLI through the production extension evaluator.
#[test]
fn check_previews_the_rewrite_and_stops_at_external_effects() {
    let sandbox = Sandbox::new();
    let file = sandbox.workspace.join("sample.star");
    fs::write(&file, r#"extension(api="experimental-1",name="Test",version="0.1.0",runs=["touch"],writes=["$LOG_BASE/logs"])
def before_command(cmd):
    if cmd.text == "helper":
        run(["touch", "ran"], timeout = 1)
    if cmd.env:
        fail("sample inherited environment")
    return change("touch changed")
def after_command(cmd, result):
    append_log("attempt", [{"command":cmd.text}])
    if cmd.changed and result.failed:
        return note(cmd.text)
"#).unwrap();
    let check = |command| {
        let output = sandbox
            .rho("tool-call")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .env("LOG_BASE", &sandbox.workspace)
            .args([
                "extensions",
                "check",
                "sample.star",
                "--command",
                command,
                "--failed",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    assert_eq!(
        check("touch original"),
        json!({"command":"touch original","effective":"touch changed","note":"touch changed","skipped_helper":null,"skipped_log":"attempt"})
    );
    assert_eq!(
        check("helper"),
        json!({"command":"helper","effective":null,"note":null,"skipped_helper":["touch","ran"],"skipped_log":null})
    );
    for path in ["original", "changed", "ran", "logs"] {
        assert!(!sandbox.workspace.join(path).exists(), "unexpected {path}");
    }
}

// Covers: a frontend must approve only the exact extension it reviewed, an
// agent must never grant access, and revocation must survive a broken file.
// Owner: daemon socket and CLI sharing one grant store outside config.toml.
#[tokio::test]
async fn approvals_are_scoped_to_the_review_and_leave_config_alone() {
    use rho_protocol::{
        methods::{ConfigSchemaMethod, ExtensionsList, ExtensionsSetEnabled},
        ClientError, ConfigSchemaParams, ErrorCode, ExtensionStatus as Status,
        ExtensionsListParams, ExtensionsSetEnabledParams as Set,
    };
    let sandbox = Sandbox::new();
    let config = &sandbox.isolated.config_path;
    let original = format!(
        "# keep this comment\r\n{}\n# trailing comment",
        fs::read_to_string(config).unwrap()
    );
    fs::write(config, &original).unwrap();
    let user = sandbox.isolated.rho_home().join("extensions");
    let project = sandbox.workspace.join(".rho/extensions");
    let script = "extension(api='experimental-1',name='Demo',version='0.1.0',runs=['cargo'])\nfail('not during review')\n";
    for dir in [&user, &project] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("demo.star"), script).unwrap();
    }
    let ambiguous = sandbox
        .rho("fixed")
        .args(["extensions", "enable", "demo", "--yes"])
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(!ambiguous.status.success());
    let error = String::from_utf8(ambiguous.stderr).unwrap();
    assert!(
        error.contains("project/demo") && error.contains("user/demo"),
        "{error}"
    );
    let client = sandbox.start_daemon("fixed").await;
    let agent = sandbox.connect_as_agent().await;
    let home = agent
        .request::<ExtensionsList>(&ExtensionsListParams::new(/*workspace*/ None))
        .await
        .unwrap();
    let own = home.entries.iter().filter(|entry| entry.path.is_some());
    assert_eq!(own.count(), 1);
    assert_eq!(home.entries[0].id, "user/demo");
    assert_eq!(home.entries[0].display_name, "Demo");
    let workspace = Some(sandbox.workspace.clone());
    let params = ExtensionsListParams::new(workspace.clone());
    let list = agent.request::<ExtensionsList>(&params).await.unwrap();
    let entry = &list.entries[0];
    assert_eq!(entry.id, "project/demo");
    assert_eq!(entry.display_name, "Demo (project/demo)");
    assert_eq!(entry.status, Status::Disabled);
    let approve = Set::enable(
        workspace.clone(),
        entry.id.clone(),
        entry.revision.clone().unwrap(),
    );
    let code = |err| match err {
        ClientError::Rpc { error, .. } => error.error_code().unwrap(),
        other => panic!("{other}"),
    };
    assert_eq!(
        code(
            agent
                .request::<ExtensionsSetEnabled>(&approve)
                .await
                .unwrap_err()
        ),
        ErrorCode::CapabilityRequired
    );
    let file = project.join("demo.star");
    fs::write(&file, format!("{script}# edited\n")).unwrap();
    assert_eq!(
        code(
            client
                .request::<ExtensionsSetEnabled>(&approve)
                .await
                .unwrap_err()
        ),
        ErrorCode::InvalidParams
    );
    fs::write(&file, script).unwrap();
    let enabled = client
        .request::<ExtensionsSetEnabled>(&approve)
        .await
        .unwrap();
    assert_eq!(enabled.entries[0].status, Status::Enabled);
    assert_eq!(enabled.entries[1].status, Status::Disabled);
    assert_eq!(fs::read_to_string(config).unwrap(), original);
    fs::write(&file, script.replace("cargo", "make")).unwrap();
    let changed = client.request::<ExtensionsList>(&params).await.unwrap();
    assert_eq!(
        changed.entries[0].status,
        Status::PermissionsChanged {
            runs: vec!["cargo".into()],
            writes: vec![]
        }
    );
    fs::write(&file, "broken(").unwrap();
    let disabled = client
        .request::<ExtensionsSetEnabled>(&Set::disable(workspace, entry.id.clone()))
        .await
        .unwrap();
    assert!(matches!(
        disabled.entries[0].status,
        Status::Invalid {
            has_grant: false,
            ..
        }
    ));
    assert_eq!(fs::read_to_string(config).unwrap(), original);
    let schema = client
        .request::<ConfigSchemaMethod>(&ConfigSchemaParams {})
        .await
        .unwrap();
    for key in schema
        .settings
        .iter()
        .map(|s| s.key.as_str())
        .chain(schema.file_only.iter().map(|t| t.key.as_str()))
    {
        assert!(
            !key.split('.')
                .any(|part| matches!(part, "extension" | "extensions")),
            "extension key in config.toml: {key}"
        );
    }
}

// Covers: turning a built-in Git host extension off or on counts for the
// daemon's next answer, without a restart and without touching config.toml,
// and Rho's own copy can't be updated or removed.
// Owner: extension inventory on the wire.
#[tokio::test]
async fn a_built_in_host_goes_off_and_on_at_once() {
    use rho_protocol::{
        methods::{ExtensionsList, ExtensionsSetEnabled, ForgeList},
        ExtensionOrigin, ExtensionsListParams, ExtensionsSetEnabledParams as Set,
    };
    let sandbox = Sandbox::new();
    let config = fs::read(&sandbox.isolated.config_path).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let codeberg = async || {
        let list = client
            .request::<ForgeList>(&Default::default())
            .await
            .unwrap();
        list.forges.iter().any(|forge| forge.host == "codeberg.org")
    };
    assert!(codeberg().await);

    let id = "built-in/gitea".to_owned();
    let off = client
        .request::<ExtensionsSetEnabled>(&Set::disable(/*workspace*/ None, id.clone()))
        .await
        .unwrap();
    let entry = off.entries.iter().find(|entry| entry.id == id).unwrap();
    assert_eq!(entry.origin, ExtensionOrigin::BuiltIn);
    assert_eq!(
        entry.definition.as_ref().unwrap().git_hosts,
        ["codeberg.org", "gitea.com"]
    );
    assert!(!codeberg().await);

    for action in ["update", "remove"] {
        let output = sandbox
            .rho("fixed")
            .args(["extensions", action, "gitea", "--yes"])
            .stderr(std::process::Stdio::piped())
            .output()
            .unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains("comes with Rho"), "{error}");
    }

    let listed = client
        .request::<ExtensionsList>(&ExtensionsListParams::new(/*workspace*/ None))
        .await
        .unwrap();
    let entry = listed.entries.iter().find(|entry| entry.id == id).unwrap();
    let revision = entry.revision.clone().unwrap();
    client
        .request::<ExtensionsSetEnabled>(&Set::enable(/*workspace*/ None, id, revision))
        .await
        .unwrap();
    assert!(codeberg().await);
    assert_eq!(fs::read(&sandbox.isolated.config_path).unwrap(), config);
}

// Covers: losing a project directory must not hide user approvals.
// Owner: extension inventory on the wire.
#[tokio::test]
async fn user_inventory_survives_a_missing_workspace() {
    use rho_protocol::{
        methods::{ExtensionsList, ExtensionsSetEnabled},
        ExtensionStatus, ExtensionsListParams, ExtensionsSetEnabledParams,
    };
    let sandbox = Sandbox::new();
    let dir = sandbox.isolated.rho_home().join("extensions");
    fs::create_dir_all(&dir).unwrap();
    let source = "extension(api='experimental-1',name='User',version='0.1.0')\n";
    fs::write(dir.join("demo.star"), source).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let workspace = Some(sandbox.workspace.join("pruned"));
    let list = client
        .request::<ExtensionsList>(&ExtensionsListParams::new(workspace.clone()))
        .await
        .unwrap();
    let entry = &list.entries[0];
    assert_eq!(entry.id, "user/demo");
    let approved = client
        .request::<ExtensionsSetEnabled>(&ExtensionsSetEnabledParams::enable(
            workspace,
            entry.id.clone(),
            entry.revision.clone().unwrap(),
        ))
        .await
        .unwrap();
    assert_eq!(approved.entries[0].status, ExtensionStatus::Enabled);
}

// Covers: a user symlink to a non-Unicode path breaks the entire JSON response.
// Owner: extension inventory on the wire.
// macOS file systems refuse such a name.
#[cfg(all(unix, not(target_os = "macos")))]
#[tokio::test]
async fn a_non_unicode_target_does_not_break_the_inventory() {
    use rho_protocol::{methods::ExtensionsList, ExtensionsListParams};
    use std::os::unix::{ffi::OsStrExt, fs::symlink};
    let sandbox = Sandbox::new();
    let dir = sandbox.isolated.rho_home().join("extensions");
    fs::create_dir_all(&dir).unwrap();
    let target = sandbox
        .workspace
        .join(std::ffi::OsStr::from_bytes(b"file-\xff"));
    fs::write(
        &target,
        "extension(api='experimental-1',name='User',version='0.1.0')\n",
    )
    .unwrap();
    symlink(target, dir.join("linked.star")).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let list = client
        .request::<ExtensionsList>(&ExtensionsListParams::default())
        .await
        .unwrap();
    assert_eq!(list.entries[0].id, "user/linked");
}

// Covers: an edit must not use stale settings, change approvals or config.toml,
// erase a removed setting, or reach another project's copy of the same script.
// Owner: workspace-scoped setting edits over the daemon socket.
#[tokio::test]
async fn setting_edits_only_change_the_reviewed_override_file() {
    use rho_protocol::{
        methods::{ExtensionsList, ExtensionsSetSetting},
        ExtensionSettingValue as Value, ExtensionStatus, ExtensionsListParams,
        ExtensionsSetSettingParams as Set,
    };
    let sandbox = Sandbox::new();
    let config = &sandbox.isolated.config_path;
    let original = format!(
        "# keep comments\r\n{}\n# preserve me",
        fs::read_to_string(config).unwrap()
    );
    fs::write(config, &original).unwrap();
    let other = sandbox.isolated.path().join("other");
    for root in [&sandbox.workspace, &other] {
        let dir = root.join(".rho/extensions/demo");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("extension.star"),r#"extension(api="experimental-1",name="Demo",version="0.1.0",settings=[setting(name="style",type="string",default="short",choices=["short","full"],description="Output format")])
fail("must not evaluate during settings review")
"#).unwrap();
    }
    let client = sandbox.start_daemon("fixed").await;
    let params = ExtensionsListParams::new(Some(sandbox.workspace.clone()));
    let list = client.request::<ExtensionsList>(&params).await.unwrap();
    let entry = &list.entries[0];
    let settings = entry.settings.as_ref().unwrap();
    assert!(settings.path.starts_with(
        sandbox
            .isolated
            .rho_home()
            .canonicalize()
            .unwrap()
            .join("state/extensions/project")
    ));
    let edit = |revision: &str, value: Option<&str>| {
        Set::new(
            params.workspace.clone(),
            entry.id.clone(),
            revision.into(),
            "style".into(),
            value.map(|v| Value::String(v.to_owned())),
        )
    };
    let set = edit(&settings.revision, Some("full"));
    let agent = sandbox.connect_as_agent().await;
    assert!(agent.request::<ExtensionsSetSetting>(&set).await.is_err());
    let mut wrong_project = set.clone();
    wrong_project.workspace = Some(other);
    assert!(client
        .request::<ExtensionsSetSetting>(&wrong_project)
        .await
        .is_err());
    assert!(!settings.path.exists());
    fs::create_dir_all(settings.path.parent().unwrap()).unwrap();
    fs::write(&settings.path, "# hand edit\nold = 3\nstyle = 'wide'\n").unwrap();
    assert!(client.request::<ExtensionsSetSetting>(&set).await.is_err());
    let changed = client.request::<ExtensionsList>(&params).await.unwrap();
    let invalid = changed.entries[0].settings.as_ref().unwrap();
    assert_eq!(invalid.unused, ["old"]);
    assert!(invalid.fields[0].error.is_some());
    assert!(client
        .request::<ExtensionsSetSetting>(&edit(&invalid.revision, Some("other")))
        .await
        .is_err());
    let saved = client
        .request::<ExtensionsSetSetting>(&edit(&invalid.revision, Some("full")))
        .await
        .unwrap();
    let saved = &saved.entries[0];
    assert_eq!(saved.status, ExtensionStatus::Disabled);
    assert_eq!(saved.revision, entry.revision);
    assert_eq!(fs::read_to_string(config).unwrap(), original);
    let current = saved.settings.as_ref().unwrap();
    assert_eq!(current.fields[0].value, Some(Value::String("full".into())));
    let reset = client
        .request::<ExtensionsSetSetting>(&edit(&current.revision, /*value*/ None))
        .await
        .unwrap();
    assert_eq!(
        reset.entries[0].settings.as_ref().unwrap().fields[0].value,
        None
    );
    assert_eq!(
        fs::read_to_string(&settings.path).unwrap(),
        "# hand edit\nold = 3\n"
    );
    assert_eq!(fs::read_to_string(config).unwrap(), original);
}

// Covers: Auto answers for the person or Bypass drops a child's guard on process start.
// Owner: the daemon's real approval routes and native tool assembly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guard_asks_a_person_before_launch_in_auto_and_delegated_bypass() {
    use super::sessions::{answer, first_request, Follower, CLASSIFIER};
    use rho_protocol::{Ask, InputAnswer, SessionEvent};
    for mode in ["auto", "bypass"] {
        let sandbox = Sandbox::new();
        sandbox.set_config(mode, CLASSIFIER);
        let dir = sandbox.isolated.rho_home().join("extensions");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("lab.star"), "extension(api='experimental-1',name='Lab',version='1')\ndef guard_command(cmd):\n    return ask('Shared GPU')\n").unwrap();
        assert!(sandbox
            .rho("tool-call")
            .args(["extensions", "enable", "lab", "--yes"])
            .status()
            .unwrap()
            .success());
        let client = sandbox.start_daemon("tool-call").await;
        let session = sandbox.new_session(&client).await;
        let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
        let command = "touch ran";
        let delegated = mode == "bypass";
        let call = if delegated {
            let process = json!({"name":"process","id":"job","arguments":{"action":"start","command":command}});
            json!({"name":"agent","id":"child","arguments":{"agent_id":"default","prompt":process.to_string()}})
        } else {
            json!({"name":"bash","id":"shell","arguments":{"command":command}})
        };
        sandbox.prompt_tool_call(&client, &session, &call).await;
        live.read_until(|event| {
            matches!(
                event,
                SessionEvent::InputRequested { .. } | SessionEvent::TurnEnded { .. }
            )
        })
        .await;
        let request = first_request(&live.events);
        let Ask::Approval(approval) = request.ask else {
            panic!("expected approval")
        };
        assert_eq!(approval.reason.lines().next(), Some("Lab: Shared GPU"));
        assert_eq!(request.subagent.is_some(), delegated);
        assert!(!sandbox.workspace.join("ran").exists());
        answer(
            &client,
            &session,
            request.id,
            InputAnswer::Deny { reason: None },
        )
        .await
        .unwrap();
        settled_job(&sandbox, &client, &session).await;
        assert!(!sandbox.workspace.join("ran").exists());
    }
}
