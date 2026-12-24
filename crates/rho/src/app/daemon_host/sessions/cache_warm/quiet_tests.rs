use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{CompactionTrigger, DeleteWork, SessionDeleteParams};
use rho_providers::model::{models_dev::ModelCost, ModelMetadata, ModelUsage};
use rho_sdk::{
    model::{ContentBlock, ModelEvent, ModelIdentity, ModelRequest, ModelResponse},
    provider::{
        ModelProvider, ProviderFuture, ProviderTurnContext, ScriptedProvider, ScriptedTurn,
    },
    ProviderError,
};
use tempfile::TempDir;
use tokio::{sync::Notify, time::timeout};

use super::super::PricedModel;
use crate::{
    app::daemon_host::{
        sessions::{
            handoff_test_support::{
                answer, compactions, failed, history, prompt, sessions_at, sessions_in, Seen,
                SUMMARY,
            },
            hold::Held,
            test_sessions::{isolated_delete_home, load_on, until, Load, TEST_BUDGET},
            LoadedSession, Sessions,
        },
        wire::session_to_wire,
    },
    app::peer_sessions::{PeerTurnEnd, Receipt},
    config::ProviderConfigs,
    quiet_compaction::AGENT_LIFETIME,
    session::SessionMark,
};

/// How long after its last request a test session's compaction is due, and
/// a few seconds for the test's own time.
const DUE: Duration =
    ProviderConfigs::OPENAI_PROMPT_CACHE_TTL.saturating_sub(Duration::from_secs(25));

/// A model on a provider with a known cache lifetime.
fn openai() -> ModelIdentity {
    ModelIdentity::new("openai", "test", "quiet")
}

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
        openai(),
        [first].into_iter().chain(summary),
    ));
    let session = priced_session(sessions, root, Arc::clone(&provider) as _).await;
    let keep = session.cache_warm.as_ref().expect("a followed cache");
    keep.compacts_quiet.set(AGENT_LIFETIME).unwrap();
    assert_eq!(prompt(sessions, &session, "do the task").await, None);
    (session, provider)
}

/// A session on `provider`, at Opus's prices.
async fn priced_session(
    sessions: &Sessions,
    root: &TempDir,
    provider: Arc<dyn ModelProvider>,
) -> Arc<LoadedSession> {
    let session = load_on(sessions, root, Load::Waking, provider).await;
    let keep = session.cache_warm.as_ref().expect("a followed cache");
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
    session
}

/// Answers as `script`, but holds each request after the first until
/// `opened`, telling `asked`.
struct HoldsLater {
    script: ScriptedProvider,
    asked: Notify,
    opened: Notify,
}

impl ModelProvider for HoldsLater {
    fn identity(&self) -> ModelIdentity {
        self.script.identity()
    }

    fn send_turn<'a>(&'a self, request: ModelRequest<'a>) -> ProviderFuture<'a> {
        self.script.send_turn(request)
    }

    fn send_turn_stream<'a>(
        &'a self,
        request: ModelRequest<'a>,
        context: ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            if !self.script.recorded_requests().is_empty() {
                self.asked.notify_one();
                tokio::select! {
                    () = self.opened.notified() => {}
                    () = request.cancellation.cancelled() => {
                        return Err(ProviderError::interrupted("cancelled"));
                    }
                }
            }
            self.script.send_turn_stream(request, context).await
        })
    }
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
// cache reported, or with automatic compaction off, is left alone; and a
// compaction that fails keeps the conversation and is not tried again on the
// same request.
// Owner: daemon quiet compaction
#[tokio::test]
async fn a_quiet_compaction_is_tried_once_on_what_a_request_cached() {
    let (kept, compacted) = (vec!["user", "assistant"], vec!["user", "summary"]);
    // (name, config, what the last request used, what the provider answers next,
    // the history after, requests sent in all)
    let cases = [
        (
            "read",
            "",
            used(Some(100_000), Some(1_000)),
            vec![answer(SUMMARY)],
            compacted.clone(),
            2,
        ),
        (
            "written after the cache was lost",
            "",
            used(Some(0), Some(100_000)),
            vec![answer(SUMMARY)],
            compacted,
            2,
        ),
        ("no cache", "", used(None, None), vec![], kept.clone(), 1),
        (
            "automatic compaction off",
            "[compaction]\nauto_compact = false\n",
            used(Some(100_000), None),
            vec![],
            kept.clone(),
            1,
        ),
        (
            // The session's model on its own history, then on a transcript.
            "every summary fails",
            "",
            used(Some(100_000), None),
            vec![failed(), failed(), answer(SUMMARY)],
            kept,
            3,
        ),
    ];
    for (name, config, usage, summary, kinds, requests) in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        std::fs::write(home.path().join("config.toml"), config).unwrap();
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

/// A session marked as the daemon marks it, its compaction under way: its
/// provider was asked for the summary, and holds it.
async fn compacting(
    sessions: &Sessions,
    root: &TempDir,
    then: impl IntoIterator<Item = ScriptedTurn>,
) -> (Arc<LoadedSession>, Arc<HoldsLater>) {
    let first = ScriptedTurn::streaming(
        vec![ModelEvent::Usage(used(Some(100_000), None))],
        ModelResponse::Assistant(vec![ContentBlock::Text("done".into())]),
    );
    let provider = Arc::new(HoldsLater {
        script: ScriptedProvider::new(openai(), [first].into_iter().chain(then)),
        asked: Notify::new(),
        opened: Notify::new(),
    });
    let session = priced_session(sessions, root, Arc::clone(&provider) as _).await;
    session.compact_when_quiet(AGENT_LIFETIME);
    assert_eq!(prompt(sessions, &session, "do the task").await, None);
    // Finished until later than any time in the test.
    change_mark(&session, SessionMark::Done { at: LATER });
    advance(DUE).await;
    timeout(TEST_BUDGET, provider.asked.notified())
        .await
        .expect("the watcher compacts the session");
    (session, provider)
}

/// A time no mark of a test's own clock reaches, in unix seconds.
const LATER: u64 = 1 << 40;

fn change_mark(session: &LoadedSession, mark: SessionMark) {
    let engine = session.engine.try_lock().unwrap();
    let runtime = engine.as_ref().unwrap().as_rho().unwrap();
    let file = runtime.saved_file().unwrap();
    file.change_mark(|_, _| Some(mark)).unwrap();
}

fn mark(session: &LoadedSession) -> Option<SessionMark> {
    let engine = session.engine.try_lock().unwrap();
    let runtime = engine.as_ref().unwrap().as_rho().unwrap();
    runtime.saved_file().unwrap().listed_mark().unwrap()
}

// Covers: a turn that runs on in a session this one started holds its
// compaction back, or one whose end waits for a turn here doesn't.
// Owner: daemon quiet compaction
#[tokio::test]
async fn only_a_result_that_waits_holds_a_quiet_compaction_back() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = sessions_in(&home);
    let (session, _provider) = quiet_session(&sessions, &root, used(None, None), []).await;
    let inbox = session.peer_wake.inbox().expect("a waking session");
    // Held throughout, so no turn takes the notice.
    let turn = session.turn();

    let child = inbox.expect_for_tests("child");
    let runs_on = session.held_back(&turn);
    child.tell_ended(None, PeerTurnEnd::Interrupted, Receipt::new(|| {}));
    let ended = session.held_back(&turn);

    assert_eq!((runs_on, ended), (false, true));
}

// Covers: a session marked before its first turn is compacted by its
// watcher, which its clients see as an automatic compaction and no handoff;
// that leaves a finished one finished, as of now; and a prompt that arrives
// meanwhile waits, then runs on the summary.
// Owner: daemon quiet compaction
#[tokio::test]
async fn a_prompt_during_a_quiet_compaction_runs_on_its_summary() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = sessions_in(&home);
    let (session, provider) =
        compacting(&sessions, &root, [answer(SUMMARY), answer("on it")]).await;

    let prompted = prompt(&sessions, &session, "and this");
    let opened = async {
        provider.opened.notify_one();
        // The prompt's own request.
        provider.asked.notified().await;
        provider.opened.notify_one();
    };
    let (ended_early, ()) = tokio::join!(prompted, opened);

    assert_eq!(ended_early, None);
    let SessionMark::Done { at } = mark(&session).unwrap() else {
        panic!("the compaction changed the mark");
    };
    assert_eq!(
        (
            at < LATER,
            history(&session).0,
            compactions(session.feed.buffered_for_tests()),
        ),
        (
            true,
            vec!["user", "summary", "user", "assistant"],
            (
                vec![
                    Seen::Started(Some(CompactionTrigger::Automatic)),
                    Seen::Completed,
                ],
                true,
            ),
        )
    );
}

// Covers: a delete of a session whose summary is being written stops that
// and deletes the session, asked once.
// Owner: daemon session delete, with the quiet compaction
#[tokio::test]
async fn a_delete_stops_a_quiet_compaction() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let root = TempDir::new().unwrap();
    let sessions = sessions_at(&home);
    let (session, _provider) = compacting(&sessions, &root, []).await;

    let delete = sessions.delete(SessionDeleteParams {
        session: session_to_wire(session.id.clone()),
        unless_attached: false,
        work: DeleteWork::Refuse,
    });
    let deleted = timeout(TEST_BUDGET, delete)
        .await
        .expect("the delete stops the compaction");

    assert_eq!(deleted.map(drop), Ok(()));
}

// Covers: a delete that refuses work under way stopping a prompt that waits
// for the summary, or one that stops work refused for the summary.
// Owner: daemon session delete, with the quiet compaction
#[tokio::test]
async fn a_delete_stops_a_prompt_behind_a_quiet_compaction_only_if_told_to() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let root = TempDir::new().unwrap();
    let sessions = sessions_at(&home);
    let (session, _provider) = compacting(&sessions, &root, []).await;

    let delete = |work| {
        sessions.delete(SessionDeleteParams {
            session: session_to_wire(session.id.clone()),
            unless_attached: false,
            work,
        })
    };
    let deletes = async {
        let state = || sessions.jobs.get(&session.job).unwrap().state;
        until(|| state().in_progress(), "the prompt waits").await;
        let refused = delete(DeleteWork::Refuse).await;
        let waits_on = state().in_progress();
        (refused.is_err(), waits_on, delete(DeleteWork::Stop).await)
    };
    let both = async { tokio::join!(prompt(&sessions, &session, "and this"), deletes) };
    let (_, (refused, waits_on, stopped)) = timeout(TEST_BUDGET, both)
        .await
        .expect("the delete stops the compaction and the prompt");

    assert_eq!((refused, waits_on, stopped.map(drop)), (true, true, Ok(())));
}
