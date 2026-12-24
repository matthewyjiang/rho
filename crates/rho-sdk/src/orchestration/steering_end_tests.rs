use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::sync::Notify;

use crate::{
    model::{
        ContentBlock, Message, ModelEvent, ModelIdentity, ModelRequest, ModelResponse, ToolCall,
        ToolSpec,
    },
    provider::{ModelProvider, ProviderFuture, ProviderTurnContext},
    tool::{Tool, ToolContext, ToolFuture, ToolInvocation, ToolOutput},
    ProviderError, ProviderErrorKind, Retryability, Rho, RunEvent, SessionOptions, UserInput,
};

/// How a turn ends after the provider took a steer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    ResponseFails,
    CancelledInResponse,
    CancelledBeforeRetry,
    CancelledInTool,
}

/// Takes the first steer of its first response, then ends as `end` says.
/// Every later response is "done".
#[derive(Debug)]
struct TakesOneSteer {
    end: End,
    calls: AtomicUsize,
    second_staged: Notify,
    last_request: Mutex<Vec<Message>>,
}

impl ModelProvider for TakesOneSteer {
    fn identity(&self) -> ModelIdentity {
        ModelIdentity::new("scripted", "test", "model")
    }

    fn send_turn<'a>(&'a self, _request: ModelRequest<'a>) -> ProviderFuture<'a> {
        unreachable!("the run streams")
    }

    fn send_turn_stream<'a>(
        &'a self,
        request: ModelRequest<'a>,
        context: ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            *self.last_request.lock().unwrap() = request.messages.to_vec();
            if self.calls.fetch_add(1, Ordering::AcqRel) > 0 {
                return Ok(ModelResponse::Assistant(vec![ContentBlock::Text(
                    "done".into(),
                )]));
            }
            let mut steering = context.steering.expect("a steering port");
            context
                .events
                .send(ModelEvent::OutputDelta("partial".into()))
                .await?;
            steering.recv().await.expect("the first steer").accept();
            self.second_staged.notified().await;
            let failure = |retryability| {
                Err(ProviderError::new(
                    ProviderErrorKind::Unavailable,
                    "failed",
                    retryability,
                ))
            };
            match self.end {
                End::ResponseFails => failure(Retryability::Permanent),
                End::CancelledBeforeRetry => failure(Retryability::Retryable),
                End::CancelledInResponse => {
                    request.cancellation.cancelled().await;
                    Err(ProviderError::interrupted("cancelled"))
                }
                End::CancelledInTool => Ok(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                    ToolCall::new("call".into(), "wait".into(), json!({})),
                )])),
            }
        })
    }
}

#[derive(Debug)]
struct WaitTool;

impl Tool for WaitTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "wait".into(),
            description: "waits for the run's cancellation".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            context.cancellation().cancelled().await;
            Ok(ToolOutput::text("stopped"))
        })
    }
}

fn labels(messages: &[Message]) -> Vec<String> {
    let text = |blocks: &[ContentBlock]| match blocks {
        [ContentBlock::Text(text)] => text.clone(),
        _ => "call".into(),
    };
    messages
        .iter()
        .map(|message| match message {
            Message::User(blocks) => format!("user {}", text(blocks)),
            Message::AbortedAssistant(message) => format!("aborted {}", text(&message.content)),
            Message::ToolResult(_) => "result".into(),
            message => format!(
                "assistant {}",
                text(message.completed_assistant_content().unwrap_or_default())
            ),
        })
        .collect()
}

// Covers: a steer the provider took was in no conversation when its response
// failed, or the turn was cancelled, before the next model request; it must be
// saved, and reported applied before the turn's end, while a steer nobody took
// is still dropped, so its sender can offer it again
// Owner: sdk orchestration
#[tokio::test(start_paused = true)]
async fn a_taken_steer_outlives_the_turn_that_ends_before_applying_it() {
    for (end, expected) in [
        (
            End::ResponseFails,
            &["user initial", "aborted partial", "user taken"][..],
        ),
        (
            End::CancelledInResponse,
            &["user initial", "aborted partial", "user taken"],
        ),
        // The retry already discarded what the failed response streamed.
        (End::CancelledBeforeRetry, &["user initial", "user taken"]),
        (
            End::CancelledInTool,
            &["user initial", "assistant call", "result", "user taken"],
        ),
    ] {
        let provider = Arc::new(TakesOneSteer {
            end,
            calls: AtomicUsize::new(0),
            second_staged: Notify::new(),
            last_request: Mutex::new(Vec::new()),
        });
        let runtime = Rho::builder()
            .provider_shared(provider.clone())
            .tool(WaitTool)
            .build()
            .unwrap();
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        let mut run = session.start(UserInput::text("initial")).await.unwrap();

        let mut taken = None;
        let mut ends = Vec::new();
        while let Some(event) = run.next_event().await {
            match event {
                RunEvent::AssistantTextDelta { .. } if taken.is_none() => {
                    taken = Some(
                        run.steer_retractable(UserInput::text("taken"))
                            .await
                            .unwrap(),
                    );
                }
                RunEvent::SteeringDelivered { .. } => {
                    run.steer_retractable(UserInput::text("staged"))
                        .await
                        .unwrap();
                    provider.second_staged.notify_one();
                    if end == End::CancelledInResponse {
                        run.cancel();
                    }
                }
                RunEvent::ProviderRetryScheduled { .. } | RunEvent::ToolStarted { .. } => {
                    run.cancel();
                }
                RunEvent::SteeringApplied { ids } => ends.push(Some(ids)),
                RunEvent::Cancelled { .. } | RunEvent::Failed { .. } => ends.push(None),
                _ => {}
            }
        }
        run.outcome().await.unwrap_err();

        assert_eq!(labels(&session.history()), expected, "{end:?}");
        assert_eq!(ends, [taken.map(|id| vec![id]), None], "{end:?}");

        let mut next = session.start(UserInput::text("next")).await.unwrap();
        while next.next_event().await.is_some() {}
        next.outcome().await.unwrap();
        assert_eq!(
            labels(&provider.last_request.lock().unwrap()),
            [expected, &["user next"]].concat(),
            "{end:?}"
        );
    }
}
