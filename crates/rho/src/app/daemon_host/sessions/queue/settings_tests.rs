use std::task::Poll;

use pretty_assertions::assert_eq;
use rho_protocol::{ModelRef, PermissionMode as Mode, SessionConfigureParams};
use tempfile::TempDir;
use tokio::time::timeout;

use super::*;
use crate::app::daemon_host::{
    sessions::{
        queue::{
            next::tests::answered,
            tests::{message, queue, queues, texts},
            Owner, Place,
        },
        test_sessions::{prompts_shown, until, TEST_BUDGET},
    },
    wire::session_to_wire,
};

fn plan() -> SessionChange {
    SessionChange::PermissionMode { mode: Mode::Plan }
}

// Covers: a message that waits starts only once a setting chosen before it
// applied; one that does not apply holds the message, with the reason.
// Kills: running it in the mode, or on the model, its person left.
// Owner: daemon session queue.
#[tokio::test]
async fn a_message_runs_only_once_the_settings_before_it_applied() {
    let unknown = SessionChange::Model {
        model: ModelRef {
            provider: "none".into(),
            model: "none".into(),
        },
        auth: None,
        setup: false,
    };
    let refused_at_once = SessionChange::Reasoning {
        level: rho_protocol::ReasoningLevel::Unknown,
    };
    for (change, applies) in [(plan(), true), (unknown, false), (refused_at_once, false)] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (sessions, session) = answered(&root, &home).await;
        // As a turn that is about to end holds it.
        let turn = session.engine.try_lock().unwrap();
        let configure = sessions.configure(SessionConfigureParams {
            session: session_to_wire(session.id.clone()),
            change: change.clone(),
        });
        tokio::pin!(configure);
        let waits = message("waits", Owner::Person);
        session.queue.add(&waits, Place::Last).unwrap();
        let mut configured = futures_util::poll!(configure.as_mut());
        sessions.run_queue(&session).await;
        assert!(session.queue.holds_any(), "{change:?}");

        drop(turn);
        if configured.is_pending() {
            configured = Poll::Ready(timeout(TEST_BUDGET, configure).await.unwrap());
        }
        let Poll::Ready(configured) = configured else {
            unreachable!("awaited above");
        };

        assert_eq!(configured.is_ok(), applies, "{change:?}");
        if applies {
            until(|| prompts_shown(&session) == 1, "the message to run").await;
            let mode = session.feed.options().permission_mode.current;
            assert_eq!(mode, Mode::Plan);
        } else {
            let state = session.queue.lock();
            assert_eq!(
                (state.held, state.problem.is_some(), prompts_shown(&session)),
                (true, true, 0)
            );
        }
    }
}

// Covers: a refused mode lets saved work run with wider permissions, or a
// setting unrelated to permissions strands it before reopen.
// Owner: daemon session queue.
#[tokio::test]
async fn only_a_permission_change_refused_before_reopen_holds_saved_messages() {
    use crate::app::daemon_host::sessions::test_sessions::{isolated_delete_home, sessions_folder};

    let Some(home) = isolated_delete_home() else {
        return;
    };
    let root = sessions_folder(&home);
    let fast = SessionChange::FastMode { enabled: true };
    for (change, held) in [(fast, false), (plan(), true)] {
        let state = TempDir::new().unwrap();
        let (sessions, session) = answered(&root, &state).await;
        let before = session.feed.options().permission_mode.current;
        assert_ne!(before, Mode::Plan);
        session
            .queue_message(&message("waiting", Owner::Person))
            .unwrap();
        sessions.loaded().remove(&session.id);
        let error = sessions
            .configure(SessionConfigureParams {
                session: session_to_wire(session.id.clone()),
                change,
            })
            .await
            .unwrap_err();
        assert_eq!(error.error_code(), Some(ErrorCode::SessionNotLoaded));
        sessions
            .loaded()
            .insert(session.id.clone(), session.clone());
        sessions.run_queue(&session).await;
        if held {
            assert!(session.turn().active.is_none());
        } else {
            until(|| prompts_shown(&session) == 1, "saved message to run").await;
        }
        assert_eq!(session.feed.options().permission_mode.current, before);
        assert!(!session.queue.settings_wait());
        assert_eq!(session.queue.listed().problem.is_some(), held);
        assert_eq!(session.queue.holds_any(), held);
        assert_eq!(prompts_shown(&session), usize::from(!held));
        if held {
            sessions
                .configure(SessionConfigureParams {
                    session: session_to_wire(session.id.clone()),
                    change: plan(),
                })
                .await
                .unwrap();
            sessions.run_queue(&session).await;
            assert_eq!(session.feed.options().permission_mode.current, Mode::Plan);
            assert!(session.queue.holds_any());
            assert!(session.turn().active.is_none());
            assert_eq!(prompts_shown(&session), 0);
            let reason = session.queue.listed().problem.unwrap();
            assert!(!reason.contains(&error.message), "{reason}");
        }
    }
    let _ = root.keep();
}

// Covers: a setting that waits is saved with the messages, whichever came
// first, until it applied; without a message nothing is kept, and a plan's
// approval drops the mode chosen before it.
// Owner: the queue's store.
#[test]
fn settings_outlive_the_daemon_with_the_messages() {
    let home = TempDir::new().unwrap();
    let left = || {
        let queue = queue(&queues(&home));
        let waits = texts(&queue.lock().messages);
        let settings = queue.take_left();
        (
            waits,
            settings.iter().map(|left| (**left).clone()).collect(),
        )
    };
    let fast = SessionChange::FastMode { enabled: true };
    let (mode, fast_mode) = (Arc::new(plan()), Arc::new(fast.clone()));
    let queues = queues(&home);
    let queue = queue(&queues);

    queue.setting_waits(&mode).unwrap();
    let without_a_message = left();
    let waits = message("waits", Owner::Person);
    queue.add(&waits, Place::Last).unwrap();
    let before_it = left();
    queue.setting_waits(&fast_mode).unwrap();
    let after_it = left();
    queue.mode_overtaken();
    let plan_approved = left();
    queue.setting_done(&fast_mode, /*problem*/ None);
    let applied = left();

    let message = || vec!["waits".to_owned()];
    assert_eq!(
        [
            without_a_message,
            before_it,
            after_it,
            plan_approved,
            applied
        ],
        [
            (vec![], vec![]),
            (message(), vec![plan()]),
            (message(), vec![plan(), fast.clone()]),
            (message(), vec![fast]),
            (message(), vec![]),
        ]
    );
}
