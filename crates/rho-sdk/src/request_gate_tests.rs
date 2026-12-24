use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use pretty_assertions::assert_eq;
use tokio::sync::Notify;

use super::{ModelRequestGate, ModelRequestGateFuture, ModelRequestPermit};
use crate::{
    model::{ContentBlock, ModelEvent, ModelIdentity, ModelResponse, ToolCall, ToolSpec},
    provider::{ScriptedProvider, ScriptedTurn},
    tool::{
        PreparedToolInvocation, Tool, ToolContext, ToolError, ToolExecutionMode, ToolFuture,
        ToolInvocation, ToolOutput, ToolPreparationContext, ToolPrepareFuture,
    },
    Error, Rho, RunEvent, SessionId, SessionOptions, StopReason, UserInput,
};

const TEST_TIMEOUT: Duration = Duration::from_secs(10);

/// A gate that admits each request once released, and counts the permits
/// it gave that are still held.
#[derive(Default)]
struct HeldGate {
    asked: Notify,
    release: Notify,
    held: Arc<AtomicUsize>,
}

struct Held(Arc<AtomicUsize>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl ModelRequestGate for HeldGate {
    fn admit<'a>(&'a self, _session_id: &'a SessionId) -> ModelRequestGateFuture<'a> {
        Box::pin(async move {
            self.asked.notify_one();
            self.release.notified().await;
            self.held.fetch_add(1, Ordering::SeqCst);
            ModelRequestPermit::holding(Held(Arc::clone(&self.held)))
        })
    }
}

fn answering() -> Arc<ScriptedProvider> {
    Arc::new(ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "gate"),
        [ScriptedTurn::completed(ModelResponse::Assistant(vec![
            ContentBlock::Text("done".into()),
        ]))],
    ))
}

async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(TEST_TIMEOUT, future)
        .await
        .expect("timed out")
}

// Covers: a run's provider request waits for the host's gate, goes once it
// admits it, and gives its permit back when the request ends.
// Owner: sdk orchestration, model request admission.
#[tokio::test]
async fn a_request_waits_for_the_gate_and_gives_its_permit_back() {
    let gate = Arc::new(HeldGate::default());
    let provider = answering();
    let session = Rho::builder()
        .provider_shared(provider.clone())
        .model_request_gate_shared(gate.clone())
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let mut run = session.start(UserInput::text("go")).await.unwrap();

    within(gate.asked.notified()).await;
    let before = provider.recorded_requests().len();
    gate.release.notify_one();
    let outcome = within(run.outcome()).await.unwrap();

    assert_eq!(
        (
            before,
            provider.recorded_requests().len(),
            outcome.stop_reason(),
            gate.held.load(Ordering::SeqCst),
        ),
        (0, 1, StopReason::EndTurn, 0)
    );
}

// Covers: a cancel ends a run whose request waits for the gate, without
// sending the request.
// Owner: sdk orchestration, model request admission.
#[tokio::test]
async fn a_cancel_ends_the_wait_for_the_gate() {
    let gate = Arc::new(HeldGate::default());
    let provider = answering();
    let session = Rho::builder()
        .provider_shared(provider.clone())
        .model_request_gate_shared(gate.clone())
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let mut run = session.start(UserInput::text("go")).await.unwrap();

    within(gate.asked.notified()).await;
    run.cancel();
    let outcome = within(run.outcome()).await;

    assert_eq!(
        (
            matches!(outcome, Err(Error::Cancelled)),
            provider.recorded_requests().len()
        ),
        (true, 0),
        "{outcome:?}"
    );
}

/// A gate that holds the second request until released, and admits every
/// other at once.
#[derive(Default)]
struct SecondHeld {
    admitted: AtomicUsize,
    asked: Notify,
    release: Notify,
}

impl ModelRequestGate for SecondHeld {
    fn admit<'a>(&'a self, _session_id: &'a SessionId) -> ModelRequestGateFuture<'a> {
        Box::pin(async move {
            if self.admitted.fetch_add(1, Ordering::SeqCst) == 1 {
                self.asked.notify_one();
                self.release.notified().await;
            }
            ModelRequestPermit::free()
        })
    }
}

/// An async tool that finishes once `done` is notified.
struct Background {
    done: Arc<Notify>,
}

impl Tool for Background {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "background".into(),
            description: "test tool".into(),
            input_schema: serde_json::json!({"type": "object"}),
        }
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Async
    }

    fn prepare<'a>(
        &'a self,
        _invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        let done = Arc::clone(&self.done);
        Box::pin(async move {
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [],
                Default::default(),
                move |_context| {
                    Box::pin(async move {
                        done.notified().await;
                        Ok(ToolOutput::text("finished"))
                    })
                },
            ))
        })
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async {
            Err(ToolError::new(
                crate::tool::ToolErrorKind::Execution,
                "use prepare",
            ))
        })
    }
}

// Covers: while a request waits for the gate, the run still serves its
// background jobs: one that finishes then is reported before the gate
// admits the request, so a job a gate waits on is never stalled behind it.
// Owner: sdk orchestration, model request admission.
#[tokio::test]
async fn a_request_waiting_for_the_gate_serves_background_jobs() {
    let gate = Arc::new(SecondHeld::default());
    let done = Arc::new(Notify::new());
    let call = ToolCall::new("call".into(), "background".into(), serde_json::json!({}));
    let provider = Arc::new(ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "gate"),
        [
            ScriptedTurn::streaming(
                vec![ModelEvent::ToolCallAccepted {
                    id: "call".into(),
                    execution: ToolExecutionMode::Async,
                }],
                ModelResponse::Assistant(vec![ContentBlock::ToolCall(call)]),
            ),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "waiting".into(),
            )])),
            // Takes the result that finished while the request waited.
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "done".into(),
            )])),
        ],
    ));
    let session = Rho::builder()
        .provider_shared(provider)
        .tool(Background {
            done: Arc::clone(&done),
        })
        .model_request_gate_shared(gate.clone())
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let mut run = session.start(UserInput::text("go")).await.unwrap();

    within(gate.asked.notified()).await;
    done.notify_one();
    let finished = within(async {
        loop {
            match run.next_event().await.expect("the run goes on") {
                RunEvent::ToolFinished { call_id, .. } => break call_id.as_str().to_owned(),
                RunEvent::Failed { message, .. } => panic!("run failed: {message}"),
                _ => {}
            }
        }
    })
    .await;
    gate.release.notify_one();
    let outcome = within(run.outcome()).await.unwrap();

    assert_eq!(
        (finished, outcome.stop_reason()),
        ("call".to_owned(), StopReason::EndTurn)
    );
}
