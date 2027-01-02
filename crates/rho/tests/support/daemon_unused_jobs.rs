//! The job a daemon registers for a saved session it reopens that no job
//! ran before, as a finished subagent's, through the real binary: opening
//! the session only to look at it leaves no job behind, and prompting it
//! does.

use pretty_assertions::assert_eq;
use rho_protocol::{methods::JobList, Client, JobKind, JobListParams, JobState, SessionId};

use super::sessions::{delegate_and_deliver, settled, Follower, Sandbox, UNLOAD_SOON};

/// The fixture that makes the tool call a prompt spells out as JSON, and
/// answers any other prompt.
const MODE: &str = "tool-call";

/// The session of a subagent that finished, which no job ran the turns of.
async fn finished_subagents_session(sandbox: &Sandbox, client: &Client) -> SessionId {
    let session = sandbox.new_session(client).await;
    let (_, run) = delegate_and_deliver(sandbox, client, &session, "explorer").await;
    run.session.unwrap()
}

/// The states of the jobs of `session`'s turns that `rho/job/list` lists.
async fn listed(client: &Client, session: &SessionId) -> Vec<JobState> {
    let jobs = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap();
    jobs.jobs
        .into_iter()
        .filter(|job| job.kind == JobKind::Session && job.session.as_ref() == Some(session))
        .map(|job| job.state)
        .collect()
}

/// Prompts `session`, whose client follows it, and waits for the answer.
async fn prompt(sandbox: &Sandbox, client: &Client, session: &SessionId) {
    let sent = sandbox.prompt_text(client, session, "What else?").await;
    assert_eq!(sent, Ok(()));
    settled(sandbox, client, |job| {
        job.kind == JobKind::Session
            && job.session.as_ref() == Some(session)
            && job.state != JobState::Idle
    })
    .await;
}

// Covers: a client that attaches to a session no job ran, prompts nothing
// and leaves, leaves no job of it once it unloads, however often it does;
// a prompt then keeps the job past the unload.
// Owner: daemon session reopen and idle unload.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_only_looked_at_leaves_no_job_once_it_unloads() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with(MODE, &UNLOAD_SOON).await;
    let session = finished_subagents_session(&sandbox, &client).await;

    // (while a client follows it, once it unloaded)
    let mut jobs = Vec::new();
    for unloads in 1..=2 {
        let (follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
        let followed = listed(&client, &session).await;
        follower.leave().await;
        sandbox.wait_unloaded(&session, unloads).await;
        jobs.push((followed, listed(&client, &session).await));
    }
    let (follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    prompt(&sandbox, &client, &session).await;
    let followed = listed(&client, &session).await;
    follower.leave().await;
    sandbox.wait_unloaded(&session, /*times*/ 3).await;
    jobs.push((followed, listed(&client, &session).await));

    let looked_at = (vec![JobState::Idle], vec![]);
    assert_eq!(
        jobs,
        [
            looked_at.clone(),
            looked_at,
            (vec![JobState::Completed], vec![JobState::Completed]),
        ],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
