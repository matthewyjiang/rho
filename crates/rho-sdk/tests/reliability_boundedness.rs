mod support;

use std::{
    future::Future,
    num::NonZeroUsize,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use rho_sdk::{
    boundary_input_channel,
    model::{
        ContentBlock, Message, ModelEvent, ModelResponse, ModelStopReason, ReplayScope, ToolSpec,
    },
    provider::{ScriptedProvider, ScriptedTurn},
    tool::{
        OperationKind, Tool, ToolContext, ToolFuture, ToolInvocation, ToolMetadata, ToolOutput,
    },
    CompactionFuture, CompactionOutput, CompactionPolicy, CompactionRequest, Compactor, Error,
    InputBoundary, ProviderError, ProviderErrorKind, Retryability, Rho, RunEvent, SessionOptions,
    SessionState, StopReason, UserInput,
};
use tokio::sync::Notify;

use support::{identity, text_response, tool_call_response, LargeOutputTool, TEST_TIMEOUT};

#[derive(Clone)]
struct DropsContextTool {
    polls: Arc<AtomicUsize>,
    release: Arc<Notify>,
}

impl Tool for DropsContextTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "drops_context".into(),
            description: "drops its context before waiting".into(),
            input_schema: serde_json::json!({"type": "object"}),
        }
    }

    fn start_metadata(&self, _arguments: &serde_json::Value) -> ToolMetadata {
        ToolMetadata::new().operation(OperationKind::Other("reliability_test".into()))
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        let polls = Arc::clone(&self.polls);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            // Drop context immediately, then wait on an explicit signal so poll
            // pressure is measurable without wall-clock sleep synchronization.
            let wait = release.notified();
            tokio::pin!(wait);
            std::future::poll_fn(|context| {
                polls.fetch_add(1, Ordering::Relaxed);
                wait.as_mut().poll(context)
            })
            .await;
            Ok(ToolOutput::text("finished"))
        })
    }
}

#[derive(Clone)]
struct BoundedCompactor {
    calls: Arc<AtomicUsize>,
    largest_input: Arc<AtomicUsize>,
}

impl Compactor for BoundedCompactor {
    fn compact<'a>(&'a self, request: CompactionRequest) -> CompactionFuture<'a> {
        Box::pin(async move {
            if request.cancellation().is_cancelled() {
                return Err(Error::Cancelled);
            }
            self.calls.fetch_add(1, Ordering::AcqRel);
            self.largest_input
                .fetch_max(request.messages().len(), Ordering::AcqRel);
            CompactionOutput::new(vec![Message::System(format!(
                "summary of {} messages",
                request.messages().len()
            ))])
        })
    }
}

#[tokio::test]
async fn closed_tool_context_channels_do_not_busy_poll_the_tool_future() {
    let provider = ScriptedProvider::new(
        identity(),
        [
            ScriptedTurn::completed(tool_call_response("drop-call", "drops_context")),
            ScriptedTurn::completed(text_response("done")),
        ],
    );
    let polls = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(Notify::new());
    let runtime = Rho::builder()
        .provider(provider)
        .tool(DropsContextTool {
            polls: Arc::clone(&polls),
            release: Arc::clone(&release),
        })
        .build()
        .unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let mut run = session
        .start(UserInput::text("exercise dropped context"))
        .await
        .unwrap();
    let mut metadata_seen = false;
    loop {
        let event = tokio::time::timeout(TEST_TIMEOUT, run.next_event())
            .await
            .expect("tool with dropped context stalled");
        match event {
            Some(RunEvent::ToolStarted { metadata, .. }) => {
                metadata_seen = matches!(
                    metadata.operation_kind(),
                    Some(OperationKind::Other(kind)) if kind == "reliability_test"
                );
                // Give a busy-polling runtime many chances to spin before release.
                for _ in 0..64 {
                    tokio::task::yield_now().await;
                }
                assert!(
                    polls.load(Ordering::Relaxed) < 100,
                    "closed context channels caused excessive tool polling"
                );
                release.notify_one();
            }
            Some(_) => {}
            None => break,
        }
    }

    assert_eq!(run.outcome().await.unwrap().text(), "done");
    assert!(metadata_seen, "tool start metadata was not propagated");
    assert_eq!(session.state(), SessionState::Completed);
    assert!(!session.is_running());
}

#[tokio::test]
async fn max_steps_completes_with_a_distinct_resumable_stop_reason() {
    let provider = ScriptedProvider::new(
        identity(),
        [ScriptedTurn::completed(tool_call_response(
            "large-call",
            "large",
        ))],
    );
    let runtime = Rho::builder()
        .provider(provider)
        .tool(LargeOutputTool { bytes: 8 })
        .max_steps(NonZeroUsize::new(1).unwrap())
        .build()
        .unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();

    let outcome = tokio::time::timeout(TEST_TIMEOUT, session.complete("one step"))
        .await
        .expect("max-steps run stalled")
        .unwrap();

    assert_eq!(outcome.stop_reason(), StopReason::MaxSteps);
    assert_eq!(session.state(), SessionState::Completed);
    assert_eq!(session.history().len(), 3);
}

// Covers: a provider-reported early stop completes the run only when the final
// model turn reports it, and stays SDK metadata outside history and host events.
// Owner: sdk orchestration
#[tokio::test]
async fn final_model_turn_stop_reason_completes_the_run_outside_history() {
    let max_tokens = ModelEvent::Stopped(ModelStopReason::MaxTokens);
    let refusal = ModelEvent::Stopped(ModelStopReason::Refusal);
    let cases = [
        (
            "truncated answer",
            vec![ScriptedTurn::streaming(
                vec![max_tokens.clone()],
                text_response("partial"),
            )],
            StopReason::MaxTokens,
        ),
        (
            "refused answer",
            vec![ScriptedTurn::streaming(
                vec![refusal],
                text_response("cannot help"),
            )],
            StopReason::Refusal,
        ),
        (
            "truncated tool step, then a full answer",
            vec![
                ScriptedTurn::streaming(vec![max_tokens], tool_call_response("call", "large")),
                ScriptedTurn::completed(text_response("done")),
            ],
            StopReason::EndTurn,
        ),
    ];
    for (name, turns, expected) in cases {
        let runtime = Rho::builder()
            .provider(ScriptedProvider::new(identity(), turns))
            .tool(LargeOutputTool { bytes: 8 })
            .build()
            .unwrap();
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        let mut run = session.start(UserInput::text("go")).await.unwrap();
        while let Some(event) = tokio::time::timeout(TEST_TIMEOUT, run.next_event())
            .await
            .expect("run stalled")
        {
            assert!(
                !matches!(event, RunEvent::ProviderContextUpdated { .. }),
                "{name}: stop reason leaked as provider context"
            );
        }

        let outcome = run.outcome().await.unwrap();
        assert_eq!(outcome.stop_reason(), expected, "{name}");
        let persisted_context = session.history().iter().any(|message| {
            matches!(message, Message::EnrichedAssistant(assistant) if !assistant.provider_context.is_empty())
        });
        assert!(!persisted_context, "{name}: stop reason entered history");
    }
}

// Covers: a turn the provider refused ends the run after one request: its tool
// calls don't run or leave provider data behind that points at them, waiting
// background input doesn't continue it, and neither an empty answer nor a
// broken stream is retried
// Owner: sdk orchestration
#[tokio::test]
async fn a_refused_turn_sends_no_further_request() {
    const FILTERED: &str = "the provider's content filter stopped the answer";
    let refusal = || vec![ModelEvent::Stopped(ModelStopReason::Refusal)];
    let mut text_and_call = tool_call_response("call", "large");
    let ModelResponse::Assistant(content) = &mut text_and_call;
    content.insert(0, ContentBlock::Text("partial".into()));
    let cases = [
        (
            "text and a tool call",
            ScriptedTurn::streaming(
                vec![
                    ModelEvent::ProviderContext {
                        kind: "signature".into(),
                        position: Some(1),
                        data: "signed".into(),
                        replay: ReplayScope::ExactModel,
                    },
                    ModelEvent::Stopped(ModelStopReason::Refusal),
                ],
                text_and_call,
            ),
            Ok(("partial".to_owned(), StopReason::Refusal)),
        ),
        (
            "only a tool call",
            ScriptedTurn::streaming(refusal(), tool_call_response("call", "large")),
            Err(FILTERED),
        ),
        (
            "nothing",
            ScriptedTurn::streaming(refusal(), ModelResponse::Assistant(Vec::new())),
            Err(FILTERED),
        ),
        (
            "a retryable failure",
            ScriptedTurn::streaming_failed(
                refusal(),
                ProviderError::new(
                    ProviderErrorKind::InvalidResponse,
                    "empty",
                    Retryability::Retryable,
                ),
            ),
            Err(FILTERED),
        ),
    ];
    for (name, turn, expected) in cases {
        let provider = ScriptedProvider::new(
            identity(),
            [turn, ScriptedTurn::completed(text_response("sent again"))],
        );
        let runtime = Rho::builder()
            .provider(provider.clone())
            .tool(LargeOutputTool { bytes: 8 })
            .build()
            .unwrap();
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        let (source, mut checkpoints) = boundary_input_channel();
        session.set_boundary_inputs(Some(source)).unwrap();
        let mut run = session.start(UserInput::text("go")).await.unwrap();
        tokio::time::timeout(TEST_TIMEOUT, async {
            loop {
                tokio::select! {
                    Some(checkpoint) = checkpoints.recv() => {
                        let input = (checkpoint.boundary() == InputBoundary::BeforeCompletion)
                            .then(|| UserInput::text("background result"));
                        checkpoint.respond(input).await;
                    }
                    event = run.next_event() => if event.is_none() { break; },
                }
            }
        })
        .await
        .expect("run stalled");

        let ended = match run.outcome().await {
            Ok(outcome) => Ok((outcome.text().to_owned(), outcome.stop_reason())),
            Err(Error::Provider(error)) => Err(error.message().to_owned()),
            Err(error) => panic!("{name}: {error:?}"),
        };
        assert_eq!(ended, expected.map_err(str::to_owned), "{name}");
        assert_eq!(provider.recorded_requests().len(), 1, "{name}");
        let kept_context = session.history().iter().any(|message| {
            matches!(message, Message::EnrichedAssistant(assistant) if !assistant.provider_context.is_empty())
        });
        assert!(
            !kept_context,
            "{name}: kept data that points at a dropped call"
        );
    }
}

#[tokio::test]
async fn long_histories_remain_bounded_across_repeated_automatic_compaction() {
    const RUNS: usize = 256;
    const TRIGGER: usize = 16;
    let turns =
        (0..RUNS).map(|index| ScriptedTurn::completed(text_response(format!("answer {index}"))));
    let provider = ScriptedProvider::new(identity(), turns);
    let calls = Arc::new(AtomicUsize::new(0));
    let largest_input = Arc::new(AtomicUsize::new(0));
    let runtime = Rho::builder()
        .provider(provider.clone())
        .compactor(BoundedCompactor {
            calls: Arc::clone(&calls),
            largest_input: Arc::clone(&largest_input),
        })
        .compaction_policy(CompactionPolicy::after_messages(
            NonZeroUsize::new(TRIGGER).unwrap(),
        ))
        .build()
        .unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();

    for index in 0..RUNS {
        let outcome = tokio::time::timeout(TEST_TIMEOUT, session.complete(format!("turn {index}")))
            .await
            .expect("long-history run stalled")
            .unwrap();
        assert_eq!(outcome.text(), format!("answer {index}"));
        assert!(session.history().len() <= TRIGGER + 1);
    }

    let completed = calls.load(Ordering::Acquire);
    assert!(completed > 20, "only {completed} compactions ran");
    assert!(largest_input.load(Ordering::Acquire) <= TRIGGER + 1);
    assert_eq!(
        session.snapshot().compaction().completed_compactions(),
        completed as u64
    );
    assert_eq!(provider.recorded_requests().len(), RUNS);
}

#[tokio::test]
async fn large_tool_output_has_one_history_copy_and_one_bounded_semantic_event() {
    const OUTPUT_BYTES: usize = 2 * 1024 * 1024;
    let provider = ScriptedProvider::new(
        identity(),
        [
            ScriptedTurn::completed(tool_call_response("large-call", "large")),
            ScriptedTurn::completed(text_response("done")),
        ],
    );
    let runtime = Rho::builder()
        .provider(provider)
        .tool(LargeOutputTool {
            bytes: OUTPUT_BYTES,
        })
        .event_capacity(NonZeroUsize::new(2).unwrap())
        .build()
        .unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let mut run = session
        .start(UserInput::text("large output"))
        .await
        .unwrap();
    let mut completed_output_bytes = None;
    let mut tool_finished_events = 0;

    while let Some(event) = tokio::time::timeout(TEST_TIMEOUT, run.next_event())
        .await
        .expect("large output event delivery stalled")
    {
        if let RunEvent::ToolFinished {
            result: rho_sdk::ToolCompletion::Completed(output),
            ..
        } = event
        {
            completed_output_bytes = Some(output.content().len());
            tool_finished_events += 1;
        }
    }
    assert_eq!(run.outcome().await.unwrap().text(), "done");
    assert_eq!(completed_output_bytes, Some(OUTPUT_BYTES));
    assert_eq!(tool_finished_events, 1);

    let history = session.history();
    assert_eq!(history.len(), 4);
    let result_bytes = history
        .iter()
        .filter_map(|message| match message {
            Message::ToolResult(result) => Some(result.content.len()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(result_bytes, [OUTPUT_BYTES]);
    let json = session.snapshot().to_json().unwrap();
    assert!(json.len() >= OUTPUT_BYTES);
    assert!(json.len() < OUTPUT_BYTES + 16 * 1024);
}

#[tokio::test]
async fn malformed_provider_streams_retry_once_then_fail_without_history_growth() {
    const EVENTS_PER_ATTEMPT: usize = 512;
    let malformed_events = (0..EVENTS_PER_ATTEMPT)
        .map(|index| ModelEvent::ToolCallDelta {
            index: index % 8,
            id: (index % 64 == 0).then(|| format!("call-{index}")),
            name: (index % 64 == 0).then(|| "malformed".to_owned()),
            arguments: "{".into(),
        })
        .collect::<Vec<_>>();
    let provider = ScriptedProvider::new(
        identity(),
        [
            ScriptedTurn::streaming(
                malformed_events.clone(),
                ModelResponse::Assistant(Vec::new()),
            ),
            ScriptedTurn::streaming(malformed_events, ModelResponse::Assistant(Vec::new())),
        ],
    );
    let runtime = Rho::builder()
        .provider(provider.clone())
        .event_capacity(NonZeroUsize::new(8).unwrap())
        .build()
        .unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let mut run = session.start(UserInput::text("malformed")).await.unwrap();
    let mut fragment_events = 0;
    let mut stream_resets = 0;
    let mut terminal_failures = 0;

    while let Some(event) = tokio::time::timeout(TEST_TIMEOUT, run.next_event())
        .await
        .expect("malformed stream stalled")
    {
        match &event {
            RunEvent::ToolCallUpdated { .. } => fragment_events += 1,
            RunEvent::ProviderStreamReset {
                reason: rho_sdk::ProviderStreamResetReason::InvalidResponse,
                ..
            } => {
                stream_resets += 1;
            }
            RunEvent::Failed { .. } => terminal_failures += 1,
            _ => {}
        }
    }
    let error = run.outcome().await.unwrap_err();
    assert!(matches!(error, Error::Provider(_)));
    assert_eq!(fragment_events, EVENTS_PER_ATTEMPT * 2);
    assert_eq!(stream_resets, 1);
    assert_eq!(terminal_failures, 1);
    assert_eq!(provider.recorded_requests().len(), 2);
    // Cooperative failure keeps the user turn so the next run can continue, but
    // abandoned invalid stream fragments must not inflate durable history.
    assert_eq!(session.history(), [Message::user_text("malformed")]);
    assert_eq!(session.revision().get(), 1);
    assert_eq!(session.state(), SessionState::Failed);
    assert!(!session.is_running());
}
