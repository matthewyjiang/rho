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
    cli(&["extensions", "enable", "project/demo", "--yes"]);
    cli(&["run", &command.to_string()]);
    assert_eq!(fs::read_to_string(&answer).unwrap(), "changed");
    fs::remove_file(&answer).unwrap();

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
