//! A whole tree on Claude Code: a lead, its orchestrator and that one's
//! worker, through a compaction in the lead and a daemon restart.

use pretty_assertions::assert_eq;
use rho_protocol::{methods::SessionAttach, JobState, SessionAttachParams};
use serde_json::{json, Value};

use super::{prompts, report_done, start, told, Stage, REPORTED};
use crate::{
    acp_leads::{end, taking_turns},
    acp_sessions::{journaled, prompt, Part},
    sessions::settled_job,
};

/// The step in which the agent's compaction of its conversation is `status`.
fn compaction(status: &str) -> Value {
    json!({"step": "update", "update": {
        "sessionUpdate": "compaction_update", "compactionId": "compaction-1", "status": status,
    }})
}

// Covers: a worker's report goes up two levels, waking the orchestrator and
// then the lead; the lead, whose turn compacts its conversation, is told
// once to read its files again, in that turn and not in a later one; and
// after a daemon restart the lead still prompts its orchestrator, which
// resumes its own conversation and reports to it.
// Owner: daemon sessions on an external runtime (a tree of rho's agents).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_tree_reports_up_rereads_after_a_compaction_and_survives_a_restart() {
    let stage = Stage::new();
    let client = stage.sandbox.start_daemon("tool-call").await;
    let lead_folder = stage.sandbox.workspace.clone();
    let orchestrator_folder = stage.folder("orchestrator-work");
    let worker_folder = stage.folder("worker-work");
    let lead = stage.open_lead(&client).await;
    stage.script(1, vec![start("orchestrator", &orchestrator_folder), end()]);
    prompt(&client, &lead, "Run the goal.", &stage.environment).await;
    let orchestrator = stage.started(&client, &lead, &lead_folder).await.remove(0);
    let starts = vec![start("pr-worker", &worker_folder), end()];
    stage.script_in(&orchestrator_folder, 1, starts);
    stage.prompt_of(&orchestrator_folder, 1).await;
    let worker = stage
        .started(&client, &orchestrator, &orchestrator_folder)
        .await
        .remove(0);

    stage.script_in(&worker_folder, 1, vec![report_done(), end()]);
    stage.script_in(&orchestrator_folder, 2, vec![report_done(), end()]);
    // The turn goes on only once rho steered it.
    stage.script(
        2,
        vec![
            compaction("in_progress"),
            compaction("completed"),
            compaction("completed"),
            json!({"step": "await_steer"}),
            end(),
        ],
    );
    let orchestrator_heard = stage.prompt_of(&orchestrator_folder, 2).await;
    stage.prompt_of(&lead_folder, 2).await;
    let compacted = settled_job(&stage.sandbox, &client, &lead).await.state;
    settled_job(&stage.sandbox, &client, &orchestrator).await;

    drop(client);
    let restarted = stage
        .sandbox
        .rho("tool-call")
        .args(["daemon", "restart"])
        .status()
        .unwrap();
    assert!(restarted.success(), "{}", stage.log());
    let client = stage.sandbox.connect().await;
    client
        .request::<SessionAttach>(&SessionAttachParams {
            session: lead.clone(),
            after: None,
            environment: stage.environment.clone(),
            setup: taking_turns(),
        })
        .await
        .unwrap_or_else(|error| panic!("the lead reopens: {error}\n{}", stage.log()));
    stage.script(3, vec![prompts(&orchestrator, "Carry on."), end()]);
    prompt(&client, &lead, "Go on.", &stage.environment).await;
    settled_job(&stage.sandbox, &client, &lead).await;
    // The orchestrator waits for its script, so it reports only once the
    // lead's turn has ended, which starts the lead's next.
    stage.script(4, vec![end()]);
    stage.script_in(&orchestrator_folder, 3, vec![report_done(), end()]);
    let heard_again = stage.prompt_of(&lead_folder, 4).await;
    settled_job(&stage.sandbox, &client, &lead).await;

    let after_restart = stage.prompt_of(&lead_folder, 3).await;
    // How many prompts, the first and each steer, each of the lead's turns
    // got.
    let lead_prompts = [1, 2, 3, 4].map(|turn| {
        let journal = stage.file_in(&lead_folder, turn, "jsonl");
        journaled(&journal, "session/prompt", Part::Param("prompt")).len()
    });
    let lead_heard: Vec<Value> = journaled(
        &stage.file_in(&lead_folder, 2, "jsonl"),
        "session/prompt",
        Part::Param("prompt"),
    );
    let report = lead_heard[0][0]["text"].as_str().unwrap_or_default();
    let resumed = [&lead_folder, &orchestrator_folder].map(|folder| {
        let journal = stage.file_in(folder, 3, "jsonl");
        journaled(&journal, "session/resume", Part::Param("sessionId")).len()
    });
    let reported =
        |session: &rho_protocol::SessionId| vec![(session.to_string(), REPORTED.to_owned())];

    assert_eq!(
        (
            compacted,
            told(&orchestrator_heard),
            told(report),
            told(&heard_again),
            lead_prompts,
            after_restart.as_str(),
            resumed,
        ),
        (
            JobState::Completed,
            reported(&worker),
            reported(&orchestrator),
            reported(&orchestrator),
            [1, 2, 1, 1],
            "Go on.",
            [1, 1],
        ),
        "{}",
        stage.log()
    );
}
