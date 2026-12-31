use std::{num::NonZeroU64, sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

use crate::{
    model::{
        context::estimate_context_tokens, ContentBlock, Message, ModelIdentity, ModelResponse,
        ToolCall, ToolSpec,
    },
    provider::{ScriptedProvider, ScriptedTurn},
    tool::{ScriptedTool, ScriptedToolOutcome, ToolOutput},
    CompactionFuture, CompactionOutput, CompactionPolicy, CompactionRequest, Compactor, Rho,
    Session, SessionOptions,
};

// On the paused clock, a blocked scripted run has no other timer to advance.
const LIMIT: Duration = Duration::from_secs(1);

struct Pending {
    request: CompactionRequest,
    release: oneshot::Sender<()>,
    returned: oneshot::Receiver<()>,
}

impl Pending {
    async fn finish(self) {
        self.release.send(()).unwrap();
        timeout(LIMIT, self.returned).await.unwrap().unwrap();
    }
}

struct GatedCompactor(mpsc::UnboundedSender<Pending>);

impl Compactor for GatedCompactor {
    fn compact<'a>(&'a self, request: CompactionRequest) -> CompactionFuture<'a> {
        Box::pin(async move {
            let (release, wait) = oneshot::channel();
            let (done, returned) = oneshot::channel();
            self.0
                .send(Pending {
                    request,
                    release,
                    returned,
                })
                .unwrap();
            if wait.await.is_err() {
                return Err(crate::ProviderError::new(
                    crate::ProviderErrorKind::Unavailable,
                    "temporarily unavailable",
                    crate::Retryability::Retryable,
                )
                .into());
            }
            let _ = done.send(());
            CompactionOutput::new(vec![Message::user_text("summary")])
        })
    }
}

fn reply() -> ScriptedTurn {
    ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
        "ok".into(),
    )]))
}

struct Script {
    session: Session,
    provider: ScriptedProvider,
    summaries: mpsc::UnboundedReceiver<Pending>,
}

impl Script {
    async fn new(turns: impl IntoIterator<Item = ScriptedTurn>, wait_at: u64) -> Self {
        let provider =
            ScriptedProvider::new(ModelIdentity::new("scripted", "test", "first"), turns);
        let spec = ToolSpec {
            name: "read".into(),
            description: "read".into(),
            input_schema: serde_json::json!({"type": "object"}),
        };
        let history = vec![
            Message::user_text("old ".repeat(2000)),
            Message::assistant_text("old answer"),
        ];
        // For short turns ("go" / "ok"), start on request one, switch on three, wait on request `wait_at`.
        let mut messages = history.clone();
        messages.push(Message::user_text("go"));
        let start = estimate_context_tokens(&messages, std::slice::from_ref(&spec));
        messages.extend([Message::assistant_text("ok"), Message::user_text("go")]);
        let turn = estimate_context_tokens(&messages, std::slice::from_ref(&spec)) - start;
        let switch = start + 2 * turn;
        let wait = start + (wait_at - 1) * turn;
        let (tx, summaries) = mpsc::unbounded_channel();
        let session = Rho::builder()
            .provider(provider.clone())
            .provider_max_retries(/*provider_max_retries*/ 0)
            .tool(ScriptedTool::new(
                spec,
                ScriptedToolOutcome::Success(ToolOutput::text("contents")),
            ))
            .compactor(GatedCompactor(tx))
            .compaction_policy(
                CompactionPolicy::at_context_tokens(NonZeroU64::new(switch).unwrap())
                    .with_background_compaction(start, wait),
            )
            .build()
            .unwrap()
            .session(
                SessionOptions::new()
                    .history(history)
                    .prompt_cache_key("shared"),
            )
            .await
            .unwrap();
        Self {
            session,
            provider,
            summaries,
        }
    }

    async fn turn(&self) {
        timeout(LIMIT, self.session.complete("go"))
            .await
            .unwrap()
            .unwrap();
    }

    async fn pending(&mut self) -> Pending {
        timeout(LIMIT, self.summaries.recv())
            .await
            .unwrap()
            .unwrap()
    }
}

// Covers: a ready summary must survive short runs without switching early or starting over.
// Owner: SDK orchestration.
#[tokio::test(start_paused = true)]
async fn short_turns_share_one_summary_until_the_switch_threshold() {
    let mut script = Script::new([reply(), reply(), reply()], /*wait_at*/ 4).await;
    script.turn().await;
    let pending = script.pending().await;
    let prefix = pending.request.messages().len();
    pending.finish().await;
    script.turn().await;
    let mut expected = vec![Message::user_text("summary")];
    expected.extend_from_slice(&script.session.history()[prefix..]);
    expected.push(Message::user_text("go"));
    script.turn().await;
    let requests = script.provider.recorded_requests();
    assert!(requests[1].messages.starts_with(&requests[0].messages));
    assert_eq!(requests[2].messages, expected);
    assert!(script.summaries.is_empty());
}

// Covers: work can proceed on the cached prefix, but not past the inclusive wait bound.
// Owner: SDK orchestration.
#[tokio::test(start_paused = true)]
async fn wait_bound_holds_the_next_request_until_the_summary_returns() {
    let mut script = Script::new([reply(), reply(), reply(), reply()], /*wait_at*/ 4).await;
    script.turn().await;
    let pending = script.pending().await;
    script.turn().await;
    script.turn().await;
    let next = script.session.complete("go");
    tokio::pin!(next);
    assert!(timeout(LIMIT, &mut next).await.is_err());
    assert_eq!(script.provider.recorded_requests().len(), 3);
    pending.finish().await;
    timeout(LIMIT, next).await.unwrap().unwrap();
    assert_eq!(
        script.provider.recorded_requests()[3].messages[0],
        Message::user_text("summary")
    );
}

// Covers: replacing history or the model must stop an in-flight summary.
// Owner: SDK orchestration.
#[tokio::test(start_paused = true)]
async fn rewind_and_model_switch_discard_pending_summaries() {
    for rewind in [true, false] {
        let mut script = Script::new([reply(), reply()], /*wait_at*/ 4).await;
        let original = script.session.history();
        script.turn().await;
        let mut stale = script.pending().await;
        let provider = if rewind {
            script.session.replace_history(original).unwrap();
            script.provider.clone()
        } else {
            let other =
                ScriptedProvider::new(ModelIdentity::new("scripted", "test", "second"), [reply()]);
            script
                .session
                .replace_provider(Arc::new(other.clone()))
                .unwrap();
            other
        };
        assert!(stale.request.cancellation().is_cancelled());
        timeout(LIMIT, stale.release.closed()).await.unwrap();
        let mut expected = script.session.history();
        expected.push(Message::user_text("go"));
        script.turn().await;
        let fresh = script.pending().await;
        assert_eq!(fresh.request.messages(), expected.as_slice());
        assert_eq!(
            provider.recorded_requests().last().unwrap().messages,
            expected
        );
    }
}

// Covers: the summary shares the live cache prefix and cannot erase intervening tool work.
// Owner: SDK orchestration.
#[tokio::test(start_paused = true)]
async fn tool_work_continues_on_the_shared_prefix_and_survives_the_switch() {
    let call = ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
        ToolCall::new("id".into(), "read".into(), serde_json::json!({})),
    )]));
    // Leave room for the tool schema overhead and result before the wait bound.
    let mut script = Script::new([call, reply(), reply()], /*wait_at*/ 10).await;
    script.turn().await;
    let pending = script.pending().await;
    let requests = script.provider.recorded_requests();
    let prefix = pending.request.messages();
    assert_eq!(prefix, requests[0].messages.as_slice());
    assert_eq!(pending.request.prompt_cache_key(), Some("shared"));
    for request in &requests {
        assert!(request.messages.starts_with(prefix));
        assert!(!request.tools.is_empty());
        assert_eq!(pending.request.tool_specs(), Some(request.tools.as_slice()));
        assert_eq!(
            pending.request.prompt_cache_key(),
            request.prompt_cache_key.as_deref()
        );
    }
    assert!(
        matches!(&requests[1].messages[prefix.len()..], [_, Message::ToolResult(result)] if result.id == "id" && result.content == "contents")
    );
    let mut expected = vec![Message::user_text("summary")];
    expected.extend_from_slice(&script.session.history()[prefix.len()..]);
    expected.push(Message::user_text("go"));
    pending.finish().await;
    script.turn().await;
    assert_eq!(script.provider.recorded_requests()[2].messages, expected);
}

// Covers: a discarded session must not leave its summary running.
// Owner: SDK orchestration.
#[tokio::test(start_paused = true)]
async fn unloading_the_session_stops_its_summary() {
    let mut script = Script::new([reply()], /*wait_at*/ 4).await;
    script.turn().await;
    let mut pending = script.pending().await;
    drop(script);
    timeout(LIMIT, pending.release.closed()).await.unwrap();
    assert!(pending.request.cancellation().is_cancelled());
}

// Covers: failed preparation must not retry on each short turn before the limit.
// Owner: SDK orchestration.
#[tokio::test(start_paused = true)]
async fn failed_preparation_waits_for_the_threshold_before_falling_back() {
    let mut script = Script::new([reply(), reply(), reply()], /*wait_at*/ 4).await;
    script.turn().await;
    let failed = script.pending().await;
    drop(failed.release);
    assert!(timeout(LIMIT, failed.returned).await.unwrap().is_err());
    script.turn().await;
    let session = script.session.clone();
    let turn = session.complete("go");
    tokio::pin!(turn);
    let fallback = tokio::select! {
        pending = script.pending() => pending,
        result = &mut turn => panic!("did not wait for fallback: {result:?}"),
    };
    let mut expected = session.history();
    expected.push(Message::user_text("go"));
    assert_eq!(fallback.request.messages(), expected.as_slice());
    fallback.finish().await;
    timeout(LIMIT, turn).await.unwrap().unwrap();
    assert_eq!(
        script.provider.recorded_requests()[2].messages,
        vec![Message::user_text("summary")]
    );
}
