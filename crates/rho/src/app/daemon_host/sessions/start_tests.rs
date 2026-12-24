use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{
    ContentBlock, DetachReason, ErrorCode, IdempotencyKey, SessionPromptParams, TurnId,
};
use tempfile::TempDir;
use tokio::time::timeout;

use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore},
    sessions::{
        engine::Engine,
        test_sessions::{load, prompts_shown, Load},
        LoadedSession, Sessions,
    },
    wire::session_to_wire,
};
use crate::{app::pull_requests::ScriptedForge, settled_file::clock};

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
