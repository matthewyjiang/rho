use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_providers::model::{models_dev::ModelCost, ModelMetadata, ModelUsage};
use rho_sdk::{
    model::{ContentBlock, ModelEvent, ModelResponse},
    provider::{ScriptedProvider, ScriptedTurn},
};
use tempfile::TempDir;

use super::super::PricedModel;
use crate::{
    app::daemon_host::sessions::{
        handoff_test_support::{answer, failed, history, model, prompt, sessions_in, SUMMARY},
        hold::Held,
        test_sessions::{load_on, Load},
        LoadedSession, Sessions,
    },
    config::ProviderConfigs,
};

/// How long after its last request a test session's compaction is due, and
/// a few seconds for the test's own time.
const DUE: Duration =
    ProviderConfigs::DEFAULT_PROMPT_CACHE_TTL.saturating_sub(Duration::from_secs(25));

/// A marked session, stepped by the test rather than a watcher, after one
/// prompt whose request used `usage`, at Opus's prices. `provider` answers
/// `summary` from then on.
async fn quiet_session(
    sessions: &Sessions,
    root: &TempDir,
    usage: ModelUsage,
    summary: impl IntoIterator<Item = ScriptedTurn>,
) -> (Arc<LoadedSession>, Arc<ScriptedProvider>) {
    let first = ScriptedTurn::streaming(
        vec![ModelEvent::Usage(usage)],
        ModelResponse::Assistant(vec![ContentBlock::Text("done".into())]),
    );
    let provider = Arc::new(ScriptedProvider::new(
        model("quiet"),
        [first].into_iter().chain(summary),
    ));
    let session = load_on(sessions, root, Load::Waking, Arc::clone(&provider) as _).await;
    let keep = session.cache_warm.as_ref().expect("a followed cache");
    keep.compacts_quiet
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let current = {
        let engine = session.engine.lock().await;
        engine.as_ref().unwrap().as_rho().unwrap().current_model()
    };
    let mut metadata = ModelMetadata::default();
    metadata.cost_default = Some(ModelCost {
        input_micros_per_m: Some(5_000_000),
        output_micros_per_m: Some(25_000_000),
        cache_read_micros_per_m: Some(500_000),
        cache_write_micros_per_m: Some(6_250_000),
    });
    keep.warming().priced = Some(PricedModel {
        provider: current.provider,
        model: current.model,
        metadata,
    });
    assert_eq!(prompt(sessions, &session, "do the task").await, None);
    (session, provider)
}

async fn advance(by: Duration) {
    tokio::time::pause();
    tokio::time::advance(by).await;
    tokio::time::resume();
}

fn used(read: Option<u64>, write: Option<u64>) -> ModelUsage {
    ModelUsage {
        cache_read_tokens: read,
        cache_write_tokens: write,
        ..ModelUsage::default()
    }
}

// Covers: a marked session whose last request read or wrote enough of the
// cache starts over from a summary once its time comes, once; one with no
// cache reported is left alone; and a compaction that fails keeps the
// conversation and is not tried again on the same request.
// Owner: daemon quiet compaction
#[tokio::test]
async fn a_quiet_compaction_is_tried_once_on_what_a_request_cached() {
    let (kept, compacted) = (vec!["user", "assistant"], vec!["user", "summary"]);
    // (name, what the last request used, what the provider answers next,
    // the history after, requests sent in all)
    let cases = [
        (
            "read",
            used(Some(100_000), Some(1_000)),
            vec![answer(SUMMARY)],
            compacted.clone(),
            2,
        ),
        (
            "written after the cache was lost",
            used(Some(0), Some(100_000)),
            vec![answer(SUMMARY)],
            compacted,
            2,
        ),
        ("no cache", used(None, None), vec![], kept.clone(), 1),
        (
            // The session's model on its own history, then on a transcript.
            "every summary fails",
            used(Some(100_000), None),
            vec![failed(), failed(), answer(SUMMARY)],
            kept,
            3,
        ),
    ];
    for (name, usage, summary, kinds, requests) in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = sessions_in(&home);
        let (session, provider) = quiet_session(&sessions, &root, usage, summary).await;
        advance(DUE).await;

        let looks = [
            session.step_quiet_compaction().await,
            session.step_quiet_compaction().await,
        ];

        assert_eq!(
            (
                looks,
                history(&session).0,
                provider.recorded_requests().len()
            ),
            ([None; 2], kinds, requests),
            "{name}"
        );
    }
}

// Covers: a session with a compaction to come stays loaded with no client
// past the unload's grace; at its time, one something holds is looked at
// again instead of compacted; and once compacted it unloads.
// Owner: daemon quiet compaction, with the idle unload
#[tokio::test]
async fn a_quiet_compaction_waits_loaded_and_only_runs_idle() {
    const GRACE: Duration = Duration::from_secs(60);
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = sessions_in(&home);
    let (session, provider) = quiet_session(
        &sessions,
        &root,
        used(Some(100_000), None),
        vec![answer(SUMMARY)],
    )
    .await;
    let idle_for_the_grace = async || {
        sessions.sweep(GRACE).await;
        advance(GRACE).await;
        sessions.sweep(GRACE).await;
        !sessions.loaded().contains_key(&session.id)
    };

    let waits = session.step_quiet_compaction().await.is_some();
    let unloaded_waiting = idle_for_the_grace().await;
    advance(DUE - GRACE).await;
    let held = Held::change(&session, &mut session.turn()).unwrap();
    let looks_again = session.step_quiet_compaction().await.is_some();
    let sent_while_held = provider.recorded_requests().len();
    drop(held);
    let looks_once_free = session.step_quiet_compaction().await.is_some();
    let compacted = history(&session).0;
    let unloaded_after = idle_for_the_grace().await;

    assert_eq!(
        (
            (waits, unloaded_waiting),
            (looks_again, sent_while_held),
            (looks_once_free, compacted),
            unloaded_after,
        ),
        (
            (true, false),
            (true, 1),
            (false, vec!["user", "summary"]),
            true
        )
    );
}
