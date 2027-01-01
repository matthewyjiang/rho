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
