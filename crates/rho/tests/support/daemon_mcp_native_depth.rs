//! A prompt keeps its target at the target's own depth, driven through the
//! native `sessions` tool like the rest of [`super`]: the depth a session's
//! turns run at comes from where it sits among the sessions that started
//! it, never from whoever prompts it, while a prompter's scope still only
//! narrows the turn it starts.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::JobList, Client, GrantAccess, GrantWorkspaces, JobListParams, SessionGrant, SessionId,
};
use serde_json::json;

use super::{answer, ask, call, elsewhere, job_of, native, started, stdio_server, stopped};
use crate::mcp::Sandbox;

/// The depth the job of every session `parent` started opened at, with the
/// session, in no order the test relies on.
async fn started_by(client: &Client, parent: &SessionId) -> Vec<(SessionId, Option<u32>)> {
    let parent = job_of(client, parent).await.id;
    client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap()
        .jobs
        .into_iter()
        .filter(|job| job.parent.as_ref() == Some(&parent))
        .filter_map(|job| {
            let depth = job.grant_limit.map(|limit| limit.depth);
            Some((job.session?, depth))
        })
        .collect()
}

// Covers: a lead an outside agent started, at depth 1, starts a child at
// depth 2; the child prompts the lead, and the lead's turn still runs at
// depth 1, so the session it starts then opens at depth 2 like its first
// child. A miss gives the lead the child's depth, one deeper than the
// child, and every session it starts after that runs too deep, until the
// depth budget refuses its starts.
// Owner: daemon session grants, a prompt's turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_from_a_session_it_started_keeps_the_lead_at_its_own_depth() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let workspace = elsewhere(&sandbox);
    let client = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let start = json!({"action": "new", "workspace": workspace, "prompt": "hello"});
    let lead = started(
        &call(
            &host,
            "new",
            json!({"workspace": workspace, "prompt": "hello"}),
        )
        .await,
    );
    stopped(&host, &lead).await;
    let child = started(&ask(&sandbox, &client, &host, &lead, start.clone()).await);
    stopped(&host, &child).await;

    let prompted = ask(
        &sandbox,
        &client,
        &host,
        &child,
        json!({"action": "prompt", "session": lead, "prompt": native(start).to_string()}),
    )
    .await;
    let lead_answer = answer(&host, &lead).await;
    let lead_depth = job_of(&client, &lead).await.grant.map(|grant| grant.depth);
    let mut depths: Vec<Option<u32>> = started_by(&client, &lead)
        .await
        .into_iter()
        .map(|(_, depth)| depth)
        .collect();
    depths.sort();

    assert_eq!(
        (prompted.is_ok(), lead_depth, depths),
        (true, Some(1), vec![Some(2), Some(2)]),
        "the lead answered: {lead_answer}\nlog:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session whose grant reaches only one workspace prompts a
// person's session, which reaches every workspace, to start a session in
// another one; the person's session's turn runs under the prompter's
// narrower scope at its own depth, 0, and refuses the start. A miss makes
// the broader session a confused deputy for the narrower one.
// Owner: daemon session grants, a prompt's turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_narrower_prompter_cannot_widen_its_targets_reach() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let outside = elsewhere(&sandbox);
    let client = sandbox.start_daemon("tool-call").await;
    let scope = json!({"access": "write", "workspaces": {"only": [sandbox.workspace]}});
    let host = stdio_server(
        &sandbox,
        "tool-call",
        &[],
        &[("RHO_SESSION_SCOPE", &scope.to_string())],
    )
    .await;
    let target = sandbox.new_session(&client).await;
    let narrow = started(
        &call(
            &host,
            "new",
            json!({"workspace": sandbox.workspace, "prompt": "hello"}),
        )
        .await,
    );
    stopped(&host, &narrow).await;
    let start_outside = native(json!({"action": "new", "workspace": outside, "prompt": "hello"}));

    let prompted = ask(
        &sandbox,
        &client,
        &host,
        &narrow,
        json!({"action": "prompt", "session": target, "prompt": start_outside.to_string()}),
    )
    .await;
    let target_answer = answer(&host, &target).await;
    let target_grant = job_of(&client, &target).await.grant;

    assert_eq!(
        (
            prompted.is_ok(),
            target_answer,
            target_grant,
            started_by(&client, &target).await
        ),
        (
            true,
            format!(
                "session {target} may not reach workspace {}; it may reach: {}",
                outside.display(),
                sandbox.workspace.display()
            ),
            Some(SessionGrant {
                depth: 0,
                access: GrantAccess::Write,
                workspaces: GrantWorkspaces::Only(vec![sandbox.workspace.clone()]),
                origin: None,
                max_permission_mode: None,
            }),
            Vec::new()
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
