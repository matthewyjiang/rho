//! Input request ids through a real daemon: a session never gives an id to
//! two of its requests, across its idle unloads and the daemon's restarts,
//! so an answer to an id from before reaches no later request, and an
//! answer that echoes a push's fingerprint reaches only the request that
//! push showed.

use std::fs;

use pretty_assertions::assert_eq;
use rho_protocol::{
    AskFingerprint, Client, DaemonFeature, ErrorCode, InputAnswer, InputRequestId,
    SessionAnswerParams, SessionAnswerQuery, SessionEvent, SessionId, TurnOutcome,
};

use super::sessions::{
    answer, answer_query, first_request, settled_job, Follower, Sandbox, UNLOAD_SOON,
};

/// The fixture that makes the tool call a prompt spells out as JSON.
const MODE: &str = "tool-call";

/// A fingerprint no request of the test asks, as a push about another
/// request carried.
const STALE: &str = "AAAAAAAAAAAAAAAAAAAAAA";

/// The daemon's flags: it unloads a session idle this long.
const DAEMON_ARGS: &[&str] = &UNLOAD_SOON;

/// How the daemon lets go of the session between its two questions.
#[derive(Clone, Copy, Debug)]
enum LetGo {
    /// It unloads the idle session, and a client's attach reopens it.
    IdleUnload,
    /// It restarts, and the new daemon reopens the session.
    Restart,
}

fn questionnaire(question: &str) -> serde_json::Value {
    serde_json::json!({
        "id": format!("ask-{question}"),
        "name": "questionnaire",
        "arguments": {"questions": [{"id": "go", "question": question, "choices": ["Yes", "No"]}]},
    })
}

/// Prompts `session` to ask `question`, with the same question id and
/// choices every time, so an answer to one fits any of them; returns the
/// request's id once it opens.
async fn ask(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    question: &str,
) -> InputRequestId {
    // Attached only until the request opens: a client that follows the
    // session would keep it loaded.
    let (mut follower, _) = Follower::attach(sandbox, session, Vec::new(), None).await;
    let call = questionnaire(question);
    sandbox.prompt_tool_call(client, session, &call).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
        .await;
    first_request(&follower.events).id
}

/// Answers `request` of `session` with `answer` as a lock-screen action
/// does, echoing `fingerprint`, the one its push carried.
async fn answer_from_push(
    client: &Client,
    session: &SessionId,
    request: InputRequestId,
    answer: InputAnswer,
    fingerprint: &str,
) -> Result<(), Option<ErrorCode>> {
    let params = SessionAnswerParams {
        session: session.clone(),
        request,
        answer,
    };
    let query = SessionAnswerQuery::new(params).checked(AskFingerprint::new(fingerprint));
    answer_query(client, &query).await
}

fn yes() -> InputAnswer {
    InputAnswer::Answers {
        answers: [("go".to_owned(), vec!["Yes".to_owned()])].into(),
    }
}

// Covers: an answer to the id of a request that closed, sent again after
// the daemon unloaded the idle session or restarted and the session asked
// again, as from a push notification that sat on a lock screen, is refused
// as not open rather than taken by the newer request, with or without the
// push's fingerprint; one whose fingerprint is not the open request's is
// refused as a mismatch and leaves that request open, which then takes the
// answer sent to its own id. A daemon that numbered each load's requests
// from 0 gave the newer request the old id, so the stale answer approved
// it.
// Owner: daemon input requests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_input_id_never_answers_a_later_request() {
    for let_go in [LetGo::IdleUnload, LetGo::Restart] {
        let sandbox = Sandbox::new();
        let mut client = sandbox.start_daemon_with(MODE, DAEMON_ARGS).await;
        let session = sandbox.new_session(&client).await;
        let staging = ask(&sandbox, &client, &session, "Deploy to staging?").await;
        answer(&client, &session, staging, yes()).await.unwrap();
        // Saved and idle, so the daemon can let it go and reopen it.
        settled_job(&sandbox, &client, &session).await;
        match let_go {
            LetGo::IdleUnload => sandbox.wait_unloaded(&session, /*times*/ 1).await,
            LetGo::Restart => {
                let stop = sandbox.rho(MODE).args(["daemon", "stop"]).status().unwrap();
                assert!(stop.success(), "log:\n{}", sandbox.isolated.daemon_log());
                client = sandbox.start_daemon_with(MODE, DAEMON_ARGS).await;
            }
        }
        let production = ask(&sandbox, &client, &session, "Deploy to production?").await;

        let stale = answer(&client, &session, staging, yes()).await;
        let stale_push = answer_from_push(&client, &session, staging, yes(), STALE).await;
        let mismatched = answer_from_push(&client, &session, production, yes(), STALE).await;
        let fresh = answer(&client, &session, production, yes()).await;

        assert_eq!(
            (
                client
                    .daemon_features()
                    .contains(&DaemonFeature::AnswerFingerprints),
                stale,
                stale_push,
                mismatched,
                fresh
            ),
            (
                true,
                Err(Some(ErrorCode::InputNotOpen)),
                Err(Some(ErrorCode::InputNotOpen)),
                Err(Some(ErrorCode::FingerprintMismatch)),
                Ok(())
            ),
            "{let_go:?}: staging was {staging}, production {production}; log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a failed job write followed by a crash must not give a later
// question the id a client saw before the crash.
// Owner: daemon input requests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_save_never_exposes_an_id_that_reopening_reuses() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho(MODE), &[]).await;
    let session = sandbox.new_session(&client).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    sandbox
        .prompt_tool_call(&client, &session, &questionnaire("Dry run?"))
        .await;
    follower
        .read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
        .await;
    let first = first_request(&follower.events).id;
    answer(&client, &session, first, yes()).await.unwrap();
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let job = settled_job(&sandbox, &client, &session).await;

    // Job list can show the end before its write finishes. Wait for the
    // record itself, then block just its replacement, not the live directory.
    let name = format!("{}.json", job.id.as_str());
    let record = sandbox.isolated.rho_home().join("daemon/jobs").join(&name);
    let before = sandbox
        .poll_until("the completed control turn on disk", async || {
            let bytes = fs::read(&record).ok()?;
            let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            (saved["state"]["ended"] == "completed").then_some(bytes)
        })
        .await;
    let saved = record.with_extension("saved");
    fs::rename(&record, &saved).unwrap();
    fs::create_dir(&record).unwrap();
    let job: serde_json::Value = serde_json::from_slice(&before).unwrap();
    let next = InputRequestId(first.0 + 1);
    assert_eq!(job["next_input_request"], next.0);

    sandbox
        .prompt_tool_call(&client, &session, &questionnaire("Staging?"))
        .await;
    follower
        .read_until(|event| {
            matches!(
                event,
                SessionEvent::InputRequested { .. } | SessionEvent::TurnEnded { .. }
            )
        })
        .await;
    let published = match &follower.events.last().unwrap().1 {
        SessionEvent::InputRequested { request } => Some(request.id),
        SessionEvent::TurnEnded {
            outcome: TurnOutcome::Failed { error },
            ..
        } => {
            assert_storage_failure(&error.message);
            settled_job(&sandbox, &client, &session).await;
            None
        }
        event => panic!("unexpected end: {event:?}"),
    };
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let log = sandbox.isolated.daemon_log();
    assert!(
        log.lines()
            .any(|line| line.contains(&name) && line.contains("could not save a record")),
        "{log}"
    );
    assert_eq!(fs::read(&saved).unwrap(), before);
    fs::remove_dir(&record).unwrap();
    fs::rename(&saved, &record).unwrap();

    let client = sandbox.start_daemon(MODE).await;
    let reopened = ask(&sandbox, &client, &session, "Production?").await;
    answer(&client, &session, reopened, yes()).await.unwrap();
    assert_eq!((published, reopened), (None, next));
}

fn assert_storage_failure(message: &str) {
    assert!(
        message.contains("could not save") && message.contains("No decision"),
        "{message}"
    );
}

// Covers: an external agent's cancelled process must not hide why its
// turn failed, whether the agent runs this session or is its child.
// Owner: daemon input publication across runtime boundaries.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_input_save_reaches_the_session_or_delegating_model() {
    use super::{
        acp_sessions::{fake_claude_playing, new_claude_session, prompt},
        sessions::settled,
    };
    use rho_protocol::JobState;
    enum Caller {
        ExternalTurn,
        ExternalChild,
        NativeChild,
    }
    for caller in [
        Caller::ExternalTurn,
        Caller::ExternalChild,
        Caller::NativeChild,
    ] {
        let sandbox = Sandbox::new();
        let environment = fake_claude_playing(&sandbox, "session_asks.json");
        sandbox.set_permission_mode("supervised");
        if matches!(caller, Caller::ExternalChild) {
            let agents = sandbox.isolated.rho_home().join("agents");
            fs::create_dir_all(&agents).unwrap();
            fs::write(agents.join("helper.md"), "---\nid: helper\ndescription: Run a command\nruntime: claude-cli\ntools: [Bash]\ninherit_claude_config: true\n---\nWork.\n").unwrap();
        }
        let client = sandbox.start_daemon(MODE).await;
        let session = match caller {
            Caller::ExternalTurn => {
                new_claude_session(&sandbox, &client, environment.clone()).await
            }
            Caller::ExternalChild | Caller::NativeChild => sandbox.new_session(&client).await,
        };
        let job = settled_job(&sandbox, &client, &session).await;
        // Block only this session's record: a child must still be able to start.
        let record = sandbox
            .isolated
            .rho_home()
            .join("daemon/jobs")
            .join(format!("{}.json", job.id.as_str()));
        if record.exists() {
            fs::rename(&record, record.with_extension("saved")).unwrap();
        }
        fs::create_dir(&record).unwrap();
        let failed = match caller {
            Caller::ExternalTurn => {
                prompt(&client, &session, "Go.", &environment).await;
                settled_job(&sandbox, &client, &session).await
            }
            Caller::ExternalChild | Caller::NativeChild => {
                let (agent, task) = match caller {
                    Caller::ExternalChild => ("helper", "Run the command.".to_owned()),
                    Caller::NativeChild => ("default", questionnaire("Deploy?").to_string()),
                    Caller::ExternalTurn => unreachable!(),
                };
                let call = serde_json::json!({"id":"delegate", "name":"agent", "arguments":{"agent_id":agent, "prompt":task}});
                sandbox
                    .prompt_tool_call_with_environment(&client, &session, &call, environment)
                    .await;
                settled(&sandbox, &client, |child| {
                    child.parent.as_ref() == Some(&job.id)
                })
                .await
            }
        };
        assert_eq!(failed.state, JobState::Failed, "{failed:?}");
        let error = failed.error.unwrap();
        assert_storage_failure(&error);
        if failed.parent.is_some() {
            sandbox
                .poll_until(
                    "the storage failure to reach the parent model",
                    async || {
                        sandbox
                            .session_records(&session)
                            .iter()
                            .any(|record| record.to_string().contains(&error))
                            .then_some(())
                    },
                )
                .await;
            settled_job(&sandbox, &client, &session).await;
        }
    }
}
