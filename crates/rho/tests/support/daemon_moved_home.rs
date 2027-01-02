//! A Rho home whose folders Rho 4.0 moved into `state/`.

use std::{collections::BTreeSet, fs, path::Path};

use pretty_assertions::assert_eq;
use serde_json::json;

use super::sessions::{files_holding, settled, settled_job, Sandbox};

fn entries(home: &Path) -> BTreeSet<String> {
    fs::read_dir(home)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.starts_with('.'))
        .collect()
}

// Covers: a person back from the 4.0 beta finds no sessions, or this Rho
// starts a second set of its files beside the moved ones.
// Owner: where Rho keeps its own files, through the isolated daemon and CLI.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_rho_4_moved_keeps_its_sessions_and_gains_no_second_files() {
    const MODE: &str = "tool-call";
    let sandbox = Sandbox::new();
    let home = sandbox.isolated.rho_home();
    let run = |text: &str| {
        let call = json!({"id": "shell", "name": "bash", "arguments": {"command": text}});
        let run = sandbox.rho(MODE).args(["run", &call.to_string()]).output();
        assert!(run.as_ref().unwrap().status.success(), "{run:?}");
    };
    let client = sandbox.start_daemon(MODE).await;
    let session = sandbox.new_session(&client).await;
    let delegate = json!({"id": "delegate", "name": "agent", "arguments": {"agent_id": "default", "prompt": "hi"}});
    sandbox.prompt_tool_call(&client, &session, &delegate).await;
    let parent = settled_job(&sandbox, &client, &session).await;
    settled(&sandbox, &client, |job| {
        job.parent.as_ref() == Some(&parent.id)
    })
    .await;
    run("true");
    drop(client);
    let stop = sandbox.rho(MODE).args(["daemon", "stop"]).status().unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());

    fs::create_dir_all(home.join("state")).unwrap();
    for name in entries(&home) {
        // The person's own, and the socket's folder.
        if !["config.toml", "tui.toml", "clients", "run", "state"].contains(&name.as_str()) {
            fs::rename(home.join(&name), home.join("state").join(&name)).unwrap();
        }
    }
    let merged = fs::read_to_string(home.join("clients/tui.toml")).unwrap_or_default();
    fs::write(home.join("tui.toml"), merged).unwrap();
    let _ = fs::remove_dir_all(home.join("clients"));
    let moved = entries(&home);

    let client = sandbox.start_daemon(MODE).await;
    let shell = json!({"id": "shell", "name": "bash", "arguments": {"command": "echo again"}});
    sandbox.prompt_tool_call(&client, &session, &shell).await;
    settled_job(&sandbox, &client, &session).await;
    run("true");
    let saved = files_holding(&home.join("state/sessions"), "echo again");
    let saved = saved.iter().any(|file| file.ends_with("session.jsonl"));
    assert_eq!((saved, entries(&home)), (true, moved));
}
