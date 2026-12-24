//! How a session that reports to its starter is marked once it reports
//! `done`, as `rho/session/list_detailed` lists it.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::SessionListDetailed, Client, SessionId, SessionListParams, SessionMark,
};
use serde_json::json;

use super::{
    super::{attach_taking_turns, native, restart},
    children, new_lead, notified_times, report, script, session_in, workspace_named, Children,
};
use crate::{mcp::Sandbox, sessions::settled_job};

/// What `session` reads as in the detailed list: its mark, and whether a
/// `done` mark is not before its `updated_at`, so clients show it finished.
async fn listed(client: &Client, session: &SessionId) -> (Option<SessionMark>, bool) {
    let rows = client
        .request::<SessionListDetailed>(&SessionListParams::default())
        .await
        .unwrap()
        .sessions;
    let row = rows
        .into_iter()
        .find(|row| row.summary.session == *session)
        .expect("the session is listed");
    let finished = match row.mark {
        Some(SessionMark::Done { at }) => at >= row.summary.updated_at,
        _ => false,
    };
    (row.mark, finished)
}

// Covers: an `orchestrator` a lead started, which links no pull request of
// its own, is marked done once its turn reports `done` to the lead, at or
// after its last save, so clients fold it as finished; the mark is saved
// with the session, so `rho daemon restart` and the lead's client
// attaching again leave it as it was. A daemon that marks a session done
// only when its pull requests merge never marks it.
// Owner: daemon session marks (a reporting session's), through the native
// `sessions` tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_orchestrator_that_reports_done_is_marked_done_across_a_restart() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let work = workspace_named(&sandbox, "orchestrator-work");
    let client = sandbox.start_daemon("tool-call").await;
    let lead = new_lead(&sandbox, &client).await.session;
    let start = native(json!({
        "action": "new",
        "workspace": work,
        "agent": "orchestrator",
        "prompt": script(&[vec![report("done")]]),
    }));
    sandbox.prompt_tool_call(&client, &lead, &start).await;
    let orchestrator = session_in(
        &children(&sandbox, &client, &lead, Children::Started, 1).await,
        None,
    );
    notified_times(&sandbox, &client, &lead, 1).await;
    // Marked just after the end the lead heard of.
    let marked = sandbox
        .poll_until("the orchestrator to be marked done", async || {
            let listed = listed(&client, &orchestrator).await;
            listed.1.then_some(listed)
        })
        .await;

    let client = restart(&sandbox).await;
    attach_taking_turns(&sandbox, &client, &lead).await;
    settled_job(&sandbox, &client, &lead).await;
    let restarted = listed(&client, &orchestrator).await;

    assert_eq!(restarted, marked, "log:\n{}", sandbox.isolated.daemon_log());
}
