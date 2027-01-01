use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{ContentBlock, ModelEvent, ModelResponse, ModelStopReason},
    provider::{ScriptedProvider, ScriptedTurn},
    ProviderError, ProviderErrorKind, Retryability,
};
use rho_sessions::{
    app::peer_sessions::{PeerTurnEnd, Receipt},
    tools::process::{KeepWarm, ProcessRole},
};
use tempfile::TempDir;
use tokio::time::timeout;

use super::super::{
    handoff_test_support::{answer, failed, model, prompt, sessions_in},
    test_sessions::{load_on, until, Load, TEST_BUDGET},
};

// Covers: a late result waits for a prompt after the provider rejects the
// exchange, but can wake a lead after a transient failure. Owner: idle wake.
#[tokio::test]
async fn a_late_result_waits_only_after_a_rejected_exchange() {
    let refusal = |content| {
        ScriptedTurn::streaming(
            vec![ModelEvent::Stopped(ModelStopReason::Refusal)],
            ModelResponse::Assistant(content),
        )
    };
    let error =
        |kind| ScriptedTurn::failed(ProviderError::new(kind, "failed", Retryability::Permanent));
    for (stopped, wakes) in [
        (refusal(vec![ContentBlock::Text("partial".into())]), false),
        (refusal(Vec::new()), false),
        (error(ProviderErrorKind::Authentication), false),
        (error(ProviderErrorKind::ContextOverflow), false),
        (error(ProviderErrorKind::Other), false),
        (error(ProviderErrorKind::InvalidResponse), true),
        (failed(), true),
    ] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = sessions_in(&home);
        let provider = ScriptedProvider::new(
            model("test"),
            [answer("started"), stopped.clone(), answer("read")],
        );
        let session = load_on(&sessions, &root, Load::Waking, Arc::new(provider)).await;
        prompt(&sessions, &session, "start").await;
        let worker = session
            .peer_wake
            .links
            .inbox()
            .unwrap()
            .expect_for_tests("worker");
        prompt(&sessions, &session, "continue").await;
        worker.tell_ended(None, PeerTurnEnd::Cancelled, Receipt::new(|| {}));
        let work = session.background.awaited().unwrap();
        assert!(work.has_result());
        let delivery = sessions.deliver_idle_results(&session, &work);
        assert_eq!(delivery.is_some(), wakes, "{stopped:?}");
        if wakes {
            until(|| session.turn().active.is_none(), "the delivery turn ends").await;
        } else {
            prompt(&sessions, &session, "next").await;
        }
        assert!(!work.has_result(), "{stopped:?}");
    }
}

// Covers: deferring a result must not let idle unload kill the work that
// will produce it. Owner: daemon idle wake and unload.
#[tokio::test]
async fn a_filtered_turn_keeps_a_live_task_until_it_can_deliver_its_result() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = sessions_in(&home);
    let refused = ScriptedTurn::streaming(
        vec![ModelEvent::Stopped(ModelStopReason::Refusal)],
        ModelResponse::Assistant(Vec::new()),
    );
    let provider = ScriptedProvider::new(model("test"), [refused, answer("read")]);
    let session = load_on(&sessions, &root, Load::Waking, Arc::new(provider)).await;
    let processes = session.background.processes().unwrap();
    let role = ProcessRole::Task {
        keep_warm: KeepWarm::Off,
    };
    let task = processes
        .start_as("sleep 300".into(), root.path(), None, role)
        .await
        .unwrap();
    prompt(&sessions, &session, "start").await;
    sessions.sweep(Duration::ZERO).await;
    sessions.sweep(Duration::ZERO).await;
    assert!(sessions.loaded().contains_key(&session.id));
    let exited = processes.notified_owned();
    processes
        .stop(&task.process_id, Duration::ZERO)
        .await
        .unwrap();
    timeout(TEST_BUDGET, exited).await.unwrap();
    let work = session.background.awaited().unwrap();
    assert!(work.has_result());
    assert_eq!(sessions.deliver_idle_results(&session, &work), None);
    prompt(&sessions, &session, "next").await;
    assert!(!work.has_result());
}
