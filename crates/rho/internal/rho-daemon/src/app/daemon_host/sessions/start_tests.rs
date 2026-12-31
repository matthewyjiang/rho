use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{
    ContentBlock, DetachReason, ErrorCode, IdempotencyKey, MessageId, SessionPromptParams, TurnId,
};
use tempfile::TempDir;
use tokio::{sync::watch, time::timeout};

use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore},
    sessions::{
        engine::Engine,
        feed::ResumeFrom,
        prompt_keys::{PromptMessage, SentBefore},
        test_sessions::{insert, load, opened_waking, prompts_shown, Load},
        turn::PromptStart,
        LoadedSession, Sessions,
    },
    wire::session_to_wire,
};
use rho_pull_requests::ScriptedForge;
use rho_sessions::settled_file::clock;

/// Bounds each wait on an explicit signal; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(5);

/// A prompt of `session` naming `key`: the turn it answers with, or the
/// code it is refused with.
async fn prompt(
    sessions: &Sessions,
    session: &LoadedSession,
    key: &str,
) -> Result<TurnId, Option<ErrorCode>> {
    let prompted = sessions.prompt(SessionPromptParams {
        author: rho_protocol::PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![ContentBlock::Text {
            text: "hello".into(),
        }],
        timeout_ms: None,
        environment: std::iter::empty::<(String, String)>().collect(),
        idempotency_key: Some(IdempotencyKey::new(key)),
        grant: None,
    });
    timeout(TEST_BUDGET, prompted)
        .await
        .expect("the daemon answers the prompt")
        .map(|prompted| prompted.response.turn)
        .map_err(|error| error.error_code())
}

/// Cancels `session`'s turn and returns once it recorded its end.
async fn end_turn(session: &LoadedSession) {
    session.cancel_turn();
    let _ended = timeout(TEST_BUDGET, session.engine.lock())
        .await
        .expect("the cancelled turn lets go of the runtime");
}

// Covers: a prompt sent again with its idempotency key starts no second
// turn and answers with the first one's turn, while that turn runs and
// after it ended; another key is another prompt, refused while the turn
// runs; and a turn that ended before it began ran nothing, so its key
// starts a turn (#1777).
// Owner: daemon session turn start.
#[tokio::test]
async fn a_prompt_sent_again_with_its_key_starts_no_second_turn() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Saved).await;

    // The provider never answers, so the turn runs until it is cancelled.
    let first = prompt(&sessions, &session, "k1").await;
    let again_while_running = prompt(&sessions, &session, "k1").await;
    let another_while_running = prompt(&sessions, &session, "k2").await;
    end_turn(&session).await;
    let again_once_ended = prompt(&sessions, &session, "k1").await;
    let shown = prompts_shown(&session);

    // A turn cancelled while it waits for the runtime ends before it began.
    let held = session.engine.try_lock().unwrap();
    let unbegun = sessions.prompt(SessionPromptParams {
        author: rho_protocol::PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![ContentBlock::Text {
            text: "hello".into(),
        }],
        timeout_ms: None,
        environment: std::iter::empty::<(String, String)>().collect(),
        idempotency_key: Some(IdempotencyKey::new("k3")),
        grant: None,
    });
    tokio::pin!(unbegun);
    assert!(futures_util::poll!(unbegun.as_mut()).is_pending());
    session.cancel_turn();
    drop(held);
    let unbegun = timeout(TEST_BUDGET, unbegun)
        .await
        .expect("the cancelled turn answers its prompt")
        .map_err(|error| error.error_code());
    drop(timeout(TEST_BUDGET, session.engine.lock()).await.unwrap());
    let again_unbegun = prompt(&sessions, &session, "k3").await;
    let shown_after = prompts_shown(&session);
    end_turn(&session).await;

    let first = first.expect("the first prompt starts a turn");
    assert_eq!(
        (
            again_while_running,
            another_while_running,
            again_once_ended,
            shown,
            unbegun.map(|_| ()),
            again_unbegun.as_ref().map(|turn| *turn != first),
            shown_after,
        ),
        (
            Ok(first.clone()),
            Err(Some(ErrorCode::SessionBusy)),
            Ok(first.clone()),
            1,
            Err(Some(ErrorCode::TurnEnded)),
            Ok(true),
            2,
        )
    );
}

// Covers: a prompt the daemon refuses because it stops or restarts is not
// saved, though its turn already waited for a save of `config.toml` to
// finish. A saved one would be in the conversation twice once the client,
// told it was refused, sent it again.
// Owner: daemon session turn start.
#[tokio::test]
async fn a_prompt_refused_by_a_stop_is_not_saved() {
    for told in [DetachReason::DaemonStopping, DetachReason::Restarting] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let session = load(&sessions, &root, Load::Saved).await;
        std::fs::write(home.path().join("config.toml"), "# being saved\n").unwrap();
        let stopped = Arc::clone(&sessions);
        clock::on_pause(move |_| stopped.begin_stop(told));

        let refused = prompt(&sessions, &session, "k1").await;
        // As the daemon's stop goes on to do, which ends the turn.
        session.handle.close();
        let engine = timeout(TEST_BUDGET, session.engine.lock())
            .await
            .expect("the stopped turn lets go of the runtime");
        let Some(Engine::Rho(runtime)) = &*engine else {
            panic!("the session keeps its runtime");
        };

        let saved = runtime.saved_history().expect("a saved session");
        assert_eq!(
            (refused, saved.message_keys().unwrap()),
            (Err(Some(ErrorCode::DaemonStopping)), Vec::new()),
            "{told:?}"
        );
        clock::on_pause(|_| {});
    }
}

// Covers: a prompt whose turn saves it, or saved it and has yet to say so, as
// the daemon begins to stop is answered with how that went, not refused: its
// client would send again what the conversation has.
// Owner: daemon session turn start.
#[tokio::test]
async fn a_prompt_being_saved_as_the_daemon_stops_is_not_refused() {
    for (saved, began, answer) in [
        (false, true, None),
        (true, true, None),
        (false, false, Some(ErrorCode::DaemonStopping)),
    ] {
        let home = TempDir::new().unwrap();
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let (turn, start) = watch::channel(PromptStart::Pending);
        let message = PromptMessage::default();
        message.saves();
        if saved {
            message.set(MessageId::new("saved"));
        }
        let sent = SentBefore {
            id: TurnId::new("turn"),
            start,
            message,
        };
        sessions.begin_stop(DetachReason::DaemonStopping);

        let answered = sessions.answer_prompt(sent, /*sent_again*/ false);
        tokio::pin!(answered);
        assert!(futures_util::poll!(answered.as_mut()).is_pending());
        if began {
            turn.send_replace(PromptStart::Began);
        }
        drop(turn);

        let refused = answered.await.err().and_then(|error| error.error_code());
        assert_eq!(refused, answer);
    }
}

// Covers: a restart continues a turn of a session a prompt reopened, with the
// setup of a client that takes the daemon's turns, only if a client followed
// it, as only one that attaches again continues it; one a client opened
// waits for that client. A miss leaves the prompting session waiting for good
// on one its client closed: it is told of no turn that is still to continue.
// Owner: daemon session turn start.
#[tokio::test]
async fn a_turn_in_a_session_a_prompt_reopened_continues_only_for_a_client_that_follows() {
    let mut continues = Vec::new();
    for (reopened_by_prompt, followed) in [(false, false), (true, true), (true, false)] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let session = LoadedSession {
            reopened_by_prompt,
            ..opened_waking(&sessions, &root).await
        };
        let session = insert(&sessions, session);
        let _client = followed.then(|| session.feed.attach(ResumeFrom::default()));

        prompt(&sessions, &session, "k1")
            .await
            .expect("the prompt starts a turn");

        let turn = sessions.jobs.get(&session.job).unwrap().turn.unwrap();
        continues.push(turn.continues_after_restart);
        end_turn(&session).await;
    }
    assert_eq!(continues, [true, true, false]);
}
