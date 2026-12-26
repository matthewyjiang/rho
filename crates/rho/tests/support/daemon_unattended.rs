//! News of a pull request a session watches, after the daemon unloaded the
//! session and restarted: the session works on it with no client connected,
//! with no more rights than it had, and a client that comes later joins it.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, SessionPullRequestList},
    Client, IdleWake, InputAnswer, JobListParams, JobState, SessionId,
    SessionPullRequestListParams, SessionSetup,
};
use serde_json::json;

use super::{
    pull_requests::{rho_reading_github, FakeGitHub, OPEN_PULL_REQUEST},
    sessions::{answer, settled_job, Follower, Sandbox, UNLOAD_SOON},
};

/// Waits until `session`'s turn waits for a person, having the daemon read
/// its pull requests now rather than at its next minute.
async fn waits_for_a_person(sandbox: &Sandbox, client: &Client, session: &SessionId) {
    client
        .request::<SessionPullRequestList>(&SessionPullRequestListParams::new(
            vec![session.clone()],
        ))
        .await
        .unwrap();
    sandbox
        .poll_until("the session to ask a person", async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap()
                .jobs;
            jobs.iter()
                .any(|job| {
                    job.session.as_ref() == Some(session) && job.state == JobState::WaitingForInput
                })
                .then_some(())
        })
        .await;
}

// Covers: a check fails on the pull request an unloaded session watches,
// after the daemon restarted and with no client attached. The session takes
// a turn for it, and though the config now says bypass it asks before it
// runs a command, as the supervised session it was. A client that attaches
// then answers it and goes on prompting it. A miss leaves the failure
// unread until a person comes, or runs the command with nobody asked.
// Owner: daemon opening of a session with no client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn news_after_a_restart_wakes_a_session_that_still_asks() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("supervised");
    let github = FakeGitHub::checks_running(&sandbox);
    let daemon = rho_reading_github(&sandbox, "tool-call", github.answer());
    let (mut daemon, client) = sandbox.spawn_daemon(daemon, &UNLOAD_SOON).await;
    let taking_turns = || SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    let session = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    let steps = json!({ "script": [
        [{
            "id": "watch",
            "name": "watch_pull_request",
            "arguments": { "pull_request": OPEN_PULL_REQUEST },
        }],
        [{ "id": "fix", "name": "bash", "arguments": { "command": "touch fixed" } }],
    ]});
    sandbox.prompt_tool_call(&client, &session, &steps).await;
    let watched = settled_job(&sandbox, &client, &session).await;
    assert_eq!(watched.state, JobState::Completed);
    sandbox.wait_unloaded(&session, 1).await;
    let stopped = sandbox.rho("tool-call").args(["daemon", "stop"]).status();
    assert!(stopped.unwrap().success());
    daemon.wait().unwrap();

    sandbox.set_permission_mode("bypass");
    github.fail_a_check();
    let daemon = rho_reading_github(&sandbox, "tool-call", github.answer());
    let (_daemon, client) = sandbox.spawn_daemon(daemon, &UNLOAD_SOON).await;
    waits_for_a_person(&sandbox, &client, &session).await;
    let fixed = sandbox.workspace.join("fixed");
    let ran_unasked = fixed.exists();

    let (_follower, attached) =
        Follower::attach_with_setup(&sandbox, &session, Vec::new(), None, taking_turns()).await;
    let [asked] = attached.inputs.as_slice() else {
        panic!("one request is open: {:?}", attached.inputs);
    };
    answer(&client, &session, asked.id, InputAnswer::AllowOnce)
        .await
        .unwrap();
    let answered = settled_job(&sandbox, &client, &session).await.state;
    sandbox.prompt(&client, &session).await.unwrap();
    let prompted = settled_job(&sandbox, &client, &session).await.state;

    assert_eq!(
        (ran_unasked, fixed.exists(), answered, prompted),
        (false, true, JobState::Completed, JobState::Completed),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
