//! A lead → orchestrator → worker workstream that `rho daemon restart`
//! stops midway: the lead hears once that it stopped, and its re-prompt
//! carries the workstream down to the worker and its report back up.

use pretty_assertions::assert_eq;
use serde_json::json;

use super::{
    attach_taking_turns, children, native, notified_times, report, restart, script, session_in,
    taking_turns, told, tool_call, workspace_named, write_agent, Children,
};
use crate::mcp::Sandbox;

/// The `sessions` call that prompts the session the notice names again.
fn prompt_notified(id: &str) -> serde_json::Value {
    let mut call = native(json!({
        "action": "prompt",
        "session": "$NOTIFIED_SESSION",
        "prompt": "carry on",
    }));
    call["id"] = json!(id);
    call
}

// Covers: a restart stops a workstream midway, its orchestrator between
// turns, owing the lead a report, and its worker's turn under way. The
// orchestrator's report survives the daemon: once the lead loads, it hears
// exactly once that the workstream stopped, and its re-prompt reopens the
// orchestrator without finding it busy with its own wake. That prompt's
// turn hears once that the worker stopped, re-prompts it, and the worker's
// report wakes the orchestrator, whose report reaches the lead exactly
// once. A miss leaves the lead waiting on a workstream for good, tells it
// twice, refuses its re-prompt, or loses the report.
// Owner: daemon wake for started sessions, across a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_stops_a_workstream_and_the_leads_reprompt_carries_it_on() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    write_agent(&sandbox, "reporter", "starter_hears: reports\n");
    let (orchestrator_work, worker_work) = (
        workspace_named(&sandbox, "orchestrator-work"),
        workspace_named(&sandbox, "worker-work"),
    );
    let client = sandbox.start_daemon("tool-call").await;
    // Works until the restart stops it; reports once prompted again.
    let worker_steps = [
        vec![tool_call(
            "bash",
            "bash",
            json!({"command": "while true; do sleep 0.02; done"}),
        )],
        vec![report("done")],
    ];
    let mut start_worker = native(json!({
        "action": "new",
        "workspace": worker_work,
        "agent": "reporter",
        "prompt": script(&worker_steps),
    }));
    start_worker["id"] = json!("worker");
    // Its re-prompt's turn takes the worker's notice with the prompt.
    let orchestrator_steps = [
        vec![start_worker],
        vec![],
        vec![prompt_notified("again")],
        vec![report("done")],
    ];
    let mut start_orchestrator = native(json!({
        "action": "new",
        "workspace": orchestrator_work,
        "agent": "reporter",
        "prompt": script(&orchestrator_steps),
    }));
    start_orchestrator["id"] = json!("orchestrator");
    let lead_steps = [vec![start_orchestrator], vec![prompt_notified("again")]];
    let lead = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    sandbox
        .prompt_tool_call(&client, &lead, &json!({ "script": lead_steps }))
        .await;
    let orchestrator = session_in(
        &children(&sandbox, &client, &lead, Children::Started, 1).await,
        None,
    );
    let worker = session_in(
        &children(&sandbox, &client, &orchestrator, Children::Running, 1).await,
        None,
    );

    let client = restart(&sandbox).await;
    attach_taking_turns(&sandbox, &client, &lead).await;
    let lead_notices = notified_times(&sandbox, &client, &lead, 2).await;
    let orchestrator_notices = notified_times(&sandbox, &client, &orchestrator, 2).await;

    assert_eq!(
        (told(&lead_notices), told(&orchestrator_notices)),
        (
            vec![
                (
                    orchestrator.to_string(),
                    "completed, but stopped without reporting: nothing is left to wake it, and \
                     its last turn ended without a report"
                        .to_owned()
                ),
                (
                    orchestrator.to_string(),
                    "completed, reporting done".to_owned()
                ),
            ],
            vec![
                (
                    worker.to_string(),
                    "interrupted, as the daemon stopped".to_owned()
                ),
                (worker.to_string(), "completed, reporting done".to_owned()),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
