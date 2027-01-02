//! A session's seen state through a real daemon (`rho/session/seen`): a
//! person seeing a session on one client clears its Done on every client,
//! in the job list a client follows and in the session list, and the
//! daemon keeps it across a restart.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, JobList, SessionListDetailed, SessionSeenMethod},
    Client, DaemonNotification, FinishedJobs, InputAnswer, JobListParams, JobListResponse,
    Notifications, SessionEvent, SessionId, SessionListParams, SessionSeen, SessionSeenParams,
};

use super::sessions::{
    answer, first_request, settled_job, Follower, Sandbox, DEADLINE, UNLOAD_SOON,
};

/// The fixture that makes the tool call a prompt spells out as JSON.
const MODE: &str = "tool-call";

/// The daemon's flags: it unloads a session idle this long, so the job
/// list's followers hear of a change only through the job registry.
const DAEMON_ARGS: &[&str] = &UNLOAD_SOON;

/// Says that a person saw `session`; what the daemon answers it keeps.
async fn see(client: &Client, session: &SessionId) -> SessionSeen {
    let params = SessionSeenParams::new(session.clone());
    client
        .request::<SessionSeenMethod>(&params)
        .await
        .expect("the daemon keeps seen state")
        .seen
}

/// What the session list says of `session`'s seen state.
async fn listed(client: &Client, session: &SessionId) -> SessionSeen {
    let page = client
        .request::<SessionListDetailed>(&SessionListParams::default())
        .await
        .unwrap();
    let row = page
        .sessions
        .into_iter()
        .find(|row| row.summary.session == *session);
    row.expect("the session is listed").seen
}

/// What `jobs` says of `session`'s seen state, as the job of its turns.
fn job_seen(jobs: &JobListResponse, session: &SessionId) -> SessionSeen {
    let job = jobs
        .jobs
        .iter()
        .find(|job| job.session.as_ref() == Some(session));
    job.expect("the session's job is listed").seen
}

/// Applies each `rho/job/changed` to `jobs` until it says `session`'s seen
/// state is `seen`.
async fn pushed_until(
    notifications: &mut Notifications,
    jobs: &mut JobListResponse,
    session: &SessionId,
    seen: SessionSeen,
) {
    while job_seen(jobs, session) != seen {
        let notification = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon pushes the change")
            .expect("the connection stays open");
        if let DaemonNotification::JobChanged(changed) = notification {
            jobs.apply(changed);
        }
    }
}

/// Waits until the daemon no longer has `session` loaded, as its job says.
async fn unloaded(sandbox: &Sandbox, client: &Client, session: &SessionId) {
    sandbox
        .poll_until("the daemon to unload the idle session", async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap();
            let job = jobs
                .jobs
                .into_iter()
                .find(|job| job.session.as_ref() == Some(session))?;
            job.live.is_none().then_some(())
        })
        .await;
}

/// Runs a turn of `session` that waits on a question, which it answers
/// once the question opens, and returns what the daemon answered a person
/// seeing the session while the turn waited.
async fn ask_then_answer(sandbox: &Sandbox, client: &Client, session: &SessionId) -> SessionSeen {
    let (mut follower, _) = Follower::attach(sandbox, session, Vec::new(), None).await;
    let call = serde_json::json!({
        "id": "ask",
        "name": "questionnaire",
        "arguments": {"questions": [{"id": "go", "question": "Ship it?", "choices": ["Yes", "No"]}]},
    });
    sandbox.prompt_tool_call(client, session, &call).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
        .await;
    // The person looks at the session while its turn waits on them.
    let while_running = see(client, session).await;
    let yes = InputAnswer::Answers {
        answers: [("go".to_owned(), vec!["Yes".to_owned()])].into(),
    };
    let request = first_request(&follower.events).id;
    answer(client, session, request, yes).await.unwrap();
    settled_job(sandbox, client, session).await;
    while_running
}

// Covers: a session at work has no turn end, so a person who sees it
// then, after a turn ended unseen, still finds it Done once the turn ends;
// seeing it then, from one client, clears Done for another client, which
// hears it in the job list it follows, also with the session unloaded,
// and reads it in the session list; seeing it again changes nothing; and
// a restarted daemon still has it. A daemon that kept no seen state
// answered `rho/session/seen` with MethodNotFound, so each client kept its
// own Done.
// Owner: daemon session seen state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seeing_a_session_clears_its_done_on_every_client_and_outlives_the_daemon() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho(MODE), DAEMON_ARGS).await;
    let session = sandbox.new_session(&client).await;
    ask_then_answer(&sandbox, &client, &session).await;
    let while_running = ask_then_answer(&sandbox, &client, &session).await;
    unloaded(&sandbox, &client, &session).await;

    let (other, mut notifications) = sandbox.connect_following().await;
    let mut jobs = other
        .request::<JobList>(&JobListParams::following(FinishedJobs::Include))
        .await
        .unwrap();
    let done_before = (
        job_seen(&jobs, &session).ended_unseen(),
        listed(&other, &session).await.ended_unseen(),
    );
    let seen = see(&client, &session).await;
    pushed_until(&mut notifications, &mut jobs, &session, seen).await;
    let seen_again = see(&client, &session).await;
    let elsewhere = listed(&other, &session).await;

    drop((other, client));
    let stop = sandbox.rho(MODE).args(["daemon", "stop"]).status().unwrap();
    assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
    daemon.wait().unwrap();
    let client = sandbox.start_daemon_with(MODE, DAEMON_ARGS).await;
    let restarted_jobs = client
        .request::<JobList>(&JobListParams::once(FinishedJobs::Include))
        .await
        .unwrap();
    let after_restart = (
        job_seen(&restarted_jobs, &session),
        listed(&client, &session).await,
    );

    assert_eq!(
        (
            while_running,
            done_before,
            seen.ended_unseen(),
            seen_again,
            elsewhere,
            after_restart,
        ),
        (
            SessionSeen::default(),
            (true, true),
            false,
            seen,
            seen,
            (seen, seen),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
