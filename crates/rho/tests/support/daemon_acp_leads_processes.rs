//! Background commands of a session that runs, or comes to run, on Claude Code:
//! each goes on by itself, and the session hears of its end once.

use pretty_assertions::assert_eq;
use rho_protocol::PermissionMode;
use serde_json::{json, Value};

use super::{
    super::{acp_sessions::prompt, sessions::settled_job},
    call, end,
    switch::{on_rho, switch},
    Stage,
};

/// The arguments that start a background command, which notes that it runs in
/// the file `name`, and says `name` as it ends, once the file `name`.go is
/// there.
fn starts(name: &str) -> Value {
    let command =
        format!("echo runs >> {name}; until [ -e {name}.go ]; do sleep 0.05; done; echo {name}");
    json!({"action": "start", "command": command})
}

// Covers: a command a lead started on rho's loop goes on as the lead switches
// to Claude Code, which hears of its end; one it starts there goes on through
// a crash of the daemon, and it hears of an end it missed, but of none twice.
// Kills: a switch that refuses or ends the command, a command lost with the
// daemon, and an end told again after each restart.
// Owner: daemon process recovery (process_recovery.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leads_commands_outlive_the_switch_and_the_daemon() {
    let stage = Stage::new();
    let sandbox = &stage.sandbox;
    let workspace = &sandbox.workspace;
    let runs = |name: &str| std::fs::read_to_string(workspace.join(name)).unwrap_or_default();
    let ends = |name: &str| std::fs::write(workspace.join(format!("{name}.go")), "").unwrap();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let lead = on_rho(&stage, &client, "lead").await;
    let start = json!({"id": "giraffe", "name": "process", "arguments": starts("giraffe")});
    prompt(&client, &lead, &start.to_string(), &stage.environment).await;
    settled_job(sandbox, &client, &lead).await;

    let mode = switch(&client, &lead).await;
    stage.script(1, vec![call("zebra", "process", starts("zebra")), end()]);
    ends("giraffe");
    let first = stage.prompt_of(workspace, 1).await;
    sandbox
        .poll_until("the second command to run", async || {
            (!runs("zebra").is_empty()).then_some(())
        })
        .await;
    settled_job(sandbox, &client, &lead).await;
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    ends("zebra");
    stage.script(2, vec![end()]);
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    // Opened by the daemon itself, it would find this machine's Claude Code.
    stage.attach(&client, &lead).await;
    let second = stage.prompt_of(workspace, 2).await;
    settled_job(sandbox, &client, &lead).await;
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    stage.script(3, vec![end()]);
    let client = sandbox.start_daemon("tool-call").await;
    stage.turn(&client, &lead).await;
    let third = stage.prompt_of(workspace, 3).await;

    let hears = |prompt: &str| ["giraffe", "zebra"].map(|name| prompt.contains(name));
    assert_eq!(
        (
            mode,
            [hears(&first), hears(&second), hears(&third)],
            [runs("giraffe"), runs("zebra")],
        ),
        (
            Ok(PermissionMode::Bypass),
            [[true, false], [false, true], [false, false]],
            ["runs\n".to_owned(), "runs\n".to_owned()],
        ),
        "{first}\n{second}\n{third}\nlog:\n{}",
        sandbox.isolated.daemon_log()
    );
}
