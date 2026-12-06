//! Input request ids through a real daemon: a session never gives an id to
//! two of its requests, across its idle unloads and the daemon's restarts,
//! so an answer to an id from before reaches no later request.

use pretty_assertions::assert_eq;
use rho_protocol::{Client, ErrorCode, InputAnswer, InputRequestId, SessionEvent, SessionId};

use super::sessions::{answer, first_request, settled_job, Follower, Sandbox};

/// The fixture that makes the tool call a prompt spells out as JSON.
const MODE: &str = "tool-call";

/// The daemon's flags: it unloads a session idle this long.
const DAEMON_ARGS: &[&str] = &["--unload-idle-after", "200ms"];

/// How the daemon lets go of the session between its two questions.
#[derive(Clone, Copy, Debug)]
enum LetGo {
    /// It unloads the idle session, and a client's attach reopens it.
    IdleUnload,
    /// It restarts, and the new daemon reopens the session.
    Restart,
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
    let call = serde_json::json!({
        "id": format!("ask-{question}"),
        "name": "questionnaire",
        "arguments": {"questions": [{"id": "go", "question": question, "choices": ["Yes", "No"]}]},
    });
    sandbox.prompt_tool_call(client, session, &call).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
        .await;
    first_request(&follower.events).id
}

fn yes() -> InputAnswer {
    InputAnswer::Answers {
        answers: [("go".to_owned(), vec!["Yes".to_owned()])].into(),
    }
}

// Covers: an answer to the id of a request that closed, sent again after
// the daemon unloaded the idle session or restarted and the session asked
// again, as from a push notification that sat on a lock screen, is refused
// as not open rather than taken by the newer request, which takes the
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
        let fresh = answer(&client, &session, production, yes()).await;

        assert_eq!(
            (stale, fresh),
            (Err(Some(ErrorCode::InputNotOpen)), Ok(())),
            "{let_go:?}: staging was {staging}, production {production}; log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}
