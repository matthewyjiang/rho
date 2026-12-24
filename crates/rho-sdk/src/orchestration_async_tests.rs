use std::{
    future::pending,
    num::NonZeroUsize,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::sync::Notify;

use crate::{
    approval_channel,
    model::{
        ContentBlock, Message, ModelEvent, ModelIdentity, ModelRequest, ModelResponse, ToolCall,
        ToolResult, ToolSpec,
    },
    provider::{ModelProvider, ProviderFuture, ScriptedProvider, ScriptedTurn},
    tool::{
        PreparedToolInvocation, Tool, ToolContext, ToolError, ToolExecutionMode, ToolFuture,
        ToolInvocation, ToolOutput, ToolPreparationContext, ToolPrepareFuture,
    },
    ApprovalDecision, CapabilityRequest, CapabilitySource, Error, PathScope, PolicyDecision, Rho,
    Run, RunEvent, SessionOptions, StopReason, ToolExecution, UserInput, WorkspacePolicy,
};

const TEST_TIMEOUT: Duration = Duration::from_secs(10);

fn tool_call(id: &str, name: &str) -> ToolCall {
    ToolCall::new(id.into(), name.into(), json!({}))
}

/// A call as history stores it after the provider accepted it as async.
fn accepted_async_call(id: &str, name: &str) -> ToolCall {
    ToolCall {
        execution: ToolExecutionMode::Async,
        ..tool_call(id, name)
    }
}

fn tool_spec(name: &str) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: "test tool".into(),
        input_schema: json!({"type": "object"}),
    }
}

fn async_accepted(call_id: &str) -> ModelEvent {
    ModelEvent::ToolCallAccepted {
        id: call_id.into(),
        execution: ToolExecutionMode::Async,
    }
}

fn identity() -> ModelIdentity {
    ModelIdentity::new("scripted", "test", "async")
}

struct GatedAsyncTool {
    name: &'static str,
    gate: Arc<Notify>,
    exclusive: bool,
}

impl Tool for GatedAsyncTool {
    fn spec(&self) -> ToolSpec {
        tool_spec(self.name)
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Async
    }

    fn prepare<'a>(
        &'a self,
        _invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        let gate = Arc::clone(&self.gate);
        let exclusive = self.exclusive;
        let name = self.name;
        Box::pin(async move {
            if exclusive {
                return Ok(PreparedToolInvocation::exclusive(
                    Default::default(),
                    move |_context| {
                        Box::pin(async move { Ok(ToolOutput::text(format!("{name} exclusive"))) })
                    },
                ));
            }
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [],
                Default::default(),
                move |_context| {
                    Box::pin(async move {
                        gate.notified().await;
                        Ok(ToolOutput::text(format!("{name} done")))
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

struct ProgressBurstAsyncTool {
    name: &'static str,
    reports: usize,
}

impl Tool for ProgressBurstAsyncTool {
    fn spec(&self) -> ToolSpec {
        tool_spec(self.name)
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Async
    }

    fn prepare<'a>(
        &'a self,
        _invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        let reports = self.reports;
        Box::pin(async move {
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [],
                Default::default(),
                move |context| {
                    Box::pin(async move {
                        for index in 0..reports {
                            assert!(
                                context
                                    .progress()
                                    .send(crate::tool::ToolProgress::new(format!(
                                        "progress {index}"
                                    )))
                                    .await
                            );
                        }
                        Ok(ToolOutput::text("done"))
                    })
                },
            ))
        })
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async { Ok(ToolOutput::text("sync")) })
    }
}

struct ImmediateAsyncTool {
    name: &'static str,
}

impl Tool for ImmediateAsyncTool {
    fn spec(&self) -> ToolSpec {
        tool_spec(self.name)
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Async
    }

    fn prepare<'a>(
        &'a self,
        _invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        let name = self.name;
        Box::pin(async move {
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [],
                Default::default(),
                move |_context| {
                    Box::pin(async move { Ok(ToolOutput::text(format!("{name} done"))) })
                },
            ))
        })
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async { Ok(ToolOutput::text("sync")) })
    }
}

struct ImmediateSyncTool {
    name: &'static str,
}

impl Tool for ImmediateSyncTool {
    fn spec(&self) -> ToolSpec {
        tool_spec(self.name)
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async { Ok(ToolOutput::text("sync")) })
    }
}

async fn next_event(run: &mut Run) -> RunEvent {
    tokio::time::timeout(TEST_TIMEOUT, run.next_event())
        .await
        .expect("run event timed out")
        .expect("run event stream closed")
}

fn tool_results_in(messages: &[Message]) -> Vec<ToolResult> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::ToolResult(result) => Some((**result).clone()),
            _ => None,
        })
        .collect()
}

fn text_turn(text: &str) -> ScriptedTurn {
    ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
        text.into(),
    )]))
}

fn async_call_turn(id: &str, name: &str) -> ScriptedTurn {
    ScriptedTurn::streaming(
        vec![async_accepted(id)],
        ModelResponse::Assistant(vec![ContentBlock::ToolCall(tool_call(id, name))]),
    )
}

#[derive(Debug)]
struct GatedSecondTurnProvider {
    calls: AtomicUsize,
    second_release: Notify,
    requests: Mutex<Vec<Vec<Message>>>,
}

impl ModelProvider for GatedSecondTurnProvider {
    fn identity(&self) -> ModelIdentity {
        identity()
    }

    fn send_turn<'a>(&'a self, _request: ModelRequest<'a>) -> ProviderFuture<'a> {
        Box::pin(async {
            Err(crate::ProviderError::new(
                crate::ProviderErrorKind::Other,
                "streaming path required",
                crate::Retryability::Permanent,
            ))
        })
    }

    fn send_turn_stream<'a>(
        &'a self,
        request: ModelRequest<'a>,
        context: crate::provider::ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        let events = context.events;
        Box::pin(async move {
            self.requests
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(request.messages.to_vec());
            match self.calls.fetch_add(1, Ordering::AcqRel) {
                0 => {
                    events.send(async_accepted("call-a")).await?;
                    Ok(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                        tool_call("call-a", "slow"),
                    )]))
                }
                1 => {
                    self.second_release.notified().await;
                    Ok(ModelResponse::Assistant(vec![ContentBlock::Text(
                        "working".into(),
                    )]))
                }
                _ => Ok(ModelResponse::Assistant(vec![ContentBlock::Text(
                    "done".into(),
                )])),
            }
        })
    }
}

// Covers: a job that finishes during the text-only turn is drained into the
// next request instead of ending the run with an unseen ToolResult.
// Owner: sdk orchestration
#[tokio::test]
async fn pending_job_then_end_turn_continues_with_result() {
    let gate = Arc::new(Notify::new());
    let provider = Arc::new(GatedSecondTurnProvider {
        calls: AtomicUsize::new(0),
        second_release: Notify::new(),
        requests: Mutex::new(Vec::new()),
    });
    let session = Rho::builder()
        .provider_shared(provider.clone())
        .tool(GatedAsyncTool {
            name: "slow",
            gate: Arc::clone(&gate),
            exclusive: false,
        })
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let (source, mut checkpoints) = crate::boundary_input_channel();
    session.set_boundary_inputs(Some(source)).unwrap();
    let mut run = session.start(UserInput::text("start")).await.unwrap();

    let mut saw_detached = false;
    let mut saw_step_2 = false;
    let mut saw_finished_after_step_2 = false;
    let mut boundaries = Vec::new();
    loop {
        let event = tokio::select! {
            Some(checkpoint) = checkpoints.recv() => {
                // Host input must not interrupt an unresolved async call's
                // continuation, but must resume collecting after it settles.
                assert!(!saw_detached || saw_finished_after_step_2);
                boundaries.push(checkpoint.boundary());
                assert!(checkpoint.respond(None).await);
                continue;
            }
            event = next_event(&mut run) => event,
        };
        match event {
            RunEvent::ToolStarted {
                execution: ToolExecution::Detached,
                ..
            } => saw_detached = true,
            RunEvent::StepStarted { step: 2, .. } => {
                assert!(saw_detached);
                saw_step_2 = true;
                gate.notify_one();
            }
            RunEvent::ToolFinished { ref call_id, .. } if call_id.as_str() == "call-a" => {
                assert!(saw_step_2);
                saw_finished_after_step_2 = true;
                provider.second_release.notify_one();
            }
            RunEvent::Completed { .. } => break,
            RunEvent::Failed { message, .. } => panic!("run failed: {message}"),
            _ => {}
        }
    }

    assert!(saw_finished_after_step_2);
    assert_eq!(
        boundaries,
        vec![
            crate::InputBoundary::BeforeProvider,
            crate::InputBoundary::BeforeProvider,
            crate::InputBoundary::BeforeCompletion
        ]
    );
    let outcome = run.outcome().await.unwrap();
    assert_eq!(outcome.stop_reason(), StopReason::EndTurn);
    let requests = provider
        .requests
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        requests[2].last(),
        Some(&Message::ToolResult(
            ToolResult::succeeded("call-a", "slow done").into()
        ))
    );
}

// Covers: a detached job that finishes while the run waits to retry its
// provider is reported then, not after a wait that may last minutes.
// Owner: sdk orchestration
#[tokio::test(start_paused = true)]
async fn a_retry_wait_reports_the_job_that_finishes_during_it() {
    let gate = Arc::new(Notify::new());
    let provider = ScriptedProvider::new(
        identity(),
        [
            async_call_turn("call-a", "slow"),
            ScriptedTurn::failed(
                crate::ProviderError::new(
                    crate::ProviderErrorKind::Unavailable,
                    "down",
                    crate::Retryability::Retryable,
                )
                .with_retry_after(Duration::from_secs(300)),
            ),
            text_turn("done"),
        ],
    );
    let session = Rho::builder()
        .provider(provider)
        .tool(GatedAsyncTool {
            name: "slow",
            gate: Arc::clone(&gate),
            exclusive: false,
        })
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let mut run = session.start(UserInput::text("start")).await.unwrap();

    // The reset is the last event before the wait starts.
    while !matches!(
        next_event(&mut run).await,
        RunEvent::ProviderStreamReset { .. }
    ) {}
    let waiting_since = tokio::time::Instant::now();
    gate.notify_one();
    let event = next_event(&mut run).await;

    assert!(
        matches!(&event, RunEvent::ToolFinished { call_id, .. } if call_id.as_str() == "call-a"),
        "{event:?}"
    );
    assert_eq!(waiting_since.elapsed(), Duration::ZERO);
}

/// Refused once with the longest wait, then replaces what it was given.
#[derive(Default)]
struct RefusedOnceCompactor(AtomicUsize);

impl crate::Compactor for RefusedOnceCompactor {
    fn compact<'a>(&'a self, _request: crate::CompactionRequest) -> crate::CompactionFuture<'a> {
        Box::pin(async move {
            if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(crate::ProviderError::new(
                    crate::ProviderErrorKind::Unavailable,
                    "down",
                    crate::Retryability::Retryable,
                )
                .with_retry_after(Duration::from_secs(300))
                .into());
            }
            crate::CompactionOutput::new(vec![Message::user_text("summary")])
        })
    }
}

// Covers: a job that finishes and a steer that arrives while the run waits to
// retry its compaction are taken at once. The result reaches the request that
// follows the compaction. So does the steer, unless that request is one the
// step already started, as after an overflow: then it reaches the next.
// Owner: sdk orchestration
#[tokio::test(start_paused = true)]
async fn a_compaction_retry_wait_keeps_the_job_and_the_steer_that_arrive() {
    let overflow = ScriptedTurn::failed(crate::ProviderError::new(
        crate::ProviderErrorKind::ContextOverflow,
        "too large",
        crate::Retryability::Permanent,
    ));
    let cases = [
        // The first request holds three messages, the second would hold four.
        (
            "automatic",
            4,
            vec![async_call_turn("call-a", "slow"), text_turn("done")],
            /*compacted*/ 1,
            /*steered*/ 1,
        ),
        (
            "overflow recovery",
            usize::MAX,
            vec![
                async_call_turn("call-a", "slow"),
                overflow,
                text_turn("done"),
                text_turn("steered"),
            ],
            /*compacted*/ 2,
            /*steered*/ 3,
        ),
    ];
    for (case, compact_at, turns, compacted, steered) in cases {
        let gate = Arc::new(Notify::new());
        let provider = ScriptedProvider::new(identity(), turns);
        let session = Rho::builder()
            .provider(provider.clone())
            .compactor(RefusedOnceCompactor::default())
            .compaction_policy(crate::CompactionPolicy::after_messages(
                NonZeroUsize::new(compact_at).unwrap(),
            ))
            .tool(GatedAsyncTool {
                name: "slow",
                gate: Arc::clone(&gate),
                exclusive: false,
            })
            .build()
            .unwrap()
            .session(SessionOptions::new().history(vec![
                Message::user_text("old ".repeat(100)),
                Message::assistant_text("old answer"),
            ]))
            .await
            .unwrap();
        let mut run = session.start(UserInput::text("start")).await.unwrap();

        while !matches!(
            next_event(&mut run).await,
            RunEvent::ProviderRetryScheduled { .. }
        ) {}
        let waiting_since = tokio::time::Instant::now();
        run.steer(UserInput::text("nudge")).await.unwrap();
        gate.notify_one();
        let event = next_event(&mut run).await;
        assert!(
            matches!(&event, RunEvent::ToolFinished { call_id, .. } if call_id.as_str() == "call-a"),
            "{case}: {event:?}"
        );
        assert_eq!(waiting_since.elapsed(), Duration::ZERO, "{case}");

        tokio::time::timeout(Duration::from_secs(600), run.outcome())
            .await
            .expect("run timed out")
            .unwrap();
        let requests = provider.recorded_requests();
        assert_eq!(requests.len(), steered + 1, "{case}");
        let sent = &requests[compacted].messages;
        assert_eq!(sent.first(), Some(&Message::user_text("summary")), "{case}");
        assert_eq!(
            tool_results_in(sent),
            [ToolResult::succeeded("call-a", "slow done")],
            "{case}"
        );
        assert_eq!(
            requests[steered].messages.last(),
            Some(&Message::user_text("nudge")),
            "{case}"
        );
    }
}

// Covers: finished async results enter history in completion order, both before
// the next model request.
// Owner: sdk orchestration
#[tokio::test]
async fn results_deliver_in_completion_order_before_next_request() {
    let gate_a = Arc::new(Notify::new());
    let gate_b = Arc::new(Notify::new());
    let provider = ScriptedProvider::new(
        identity(),
        [
            ScriptedTurn::streaming(
                vec![async_accepted("call-a"), async_accepted("call-b")],
                ModelResponse::Assistant(vec![
                    ContentBlock::ToolCall(tool_call("call-a", "alpha")),
                    ContentBlock::ToolCall(tool_call("call-b", "beta")),
                ]),
            ),
            text_turn("waiting"),
            text_turn("done"),
        ],
    );
    let session = Rho::builder()
        .provider(provider.clone())
        .max_parallel_tools(NonZeroUsize::new(2).unwrap())
        .tool(GatedAsyncTool {
            name: "alpha",
            gate: Arc::clone(&gate_a),
            exclusive: false,
        })
        .tool(GatedAsyncTool {
            name: "beta",
            gate: Arc::clone(&gate_b),
            exclusive: false,
        })
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let mut run = session.start(UserInput::text("start")).await.unwrap();

    loop {
        match next_event(&mut run).await {
            RunEvent::StepStarted { step: 2, .. } => {
                gate_b.notify_one();
                gate_a.notify_one();
            }
            RunEvent::Completed { .. } => break,
            RunEvent::Failed { message, .. } => panic!("run failed: {message}"),
            _ => {}
        }
    }

    let requests = provider.recorded_requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        tool_results_in(&requests[2].messages),
        vec![
            ToolResult::succeeded("call-b", "beta done"),
            ToolResult::succeeded("call-a", "alpha done"),
        ]
    );
}

// Covers: detached calls cannot exceed the run-wide tool concurrency limit.
// Owner: sdk orchestration
#[tokio::test(start_paused = true)]
async fn detached_jobs_respect_max_parallel_tools() {
    let gate_a = Arc::new(Notify::new());
    let gate_b = Arc::new(Notify::new());
    let provider = ScriptedProvider::new(
        identity(),
        [
            ScriptedTurn::streaming(
                vec![async_accepted("call-a"), async_accepted("call-b")],
                ModelResponse::Assistant(vec![
                    ContentBlock::ToolCall(tool_call("call-a", "alpha")),
                    ContentBlock::ToolCall(tool_call("call-b", "beta")),
                ]),
            ),
            text_turn("waiting"),
            text_turn("done"),
        ],
    );
    let session = Rho::builder()
        .provider(provider)
        .max_parallel_tools(NonZeroUsize::new(1).unwrap())
        .tool(GatedAsyncTool {
            name: "alpha",
            gate: Arc::clone(&gate_a),
            exclusive: false,
        })
        .tool(GatedAsyncTool {
            name: "beta",
            gate: Arc::clone(&gate_b),
            exclusive: false,
        })
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let mut run = session.start(UserInput::text("start")).await.unwrap();

    loop {
        if matches!(
            next_event(&mut run).await,
            RunEvent::ToolStarted { ref call_id, execution: ToolExecution::Detached, .. } if call_id.as_str() == "call-a"
        ) {
            break;
        }
    }
    assert!(
        tokio::time::timeout(TEST_TIMEOUT, run.next_event())
            .await
            .is_err(),
        "second detached job started while the only execution slot was occupied"
    );

    gate_a.notify_one();
    loop {
        if matches!(
            next_event(&mut run).await,
            RunEvent::ToolStarted { ref call_id, execution: ToolExecution::Detached, .. } if call_id.as_str() == "call-b"
        ) {
            break;
        }
    }
    gate_b.notify_one();
    tokio::time::timeout(TEST_TIMEOUT, run.outcome())
        .await
        .expect("run timed out")
        .unwrap();
}

// Covers: starting a queued detached call keeps draining progress from the
// running call, so a full bounded progress channel cannot deadlock the slot.
// Owner: sdk orchestration
#[tokio::test]
async fn queued_async_start_drains_running_job_progress() {
    let event_capacity = NonZeroUsize::new(2).unwrap();
    let provider = ScriptedProvider::new(
        identity(),
        [
            ScriptedTurn::streaming(
                vec![async_accepted("call-a"), async_accepted("call-b")],
                ModelResponse::Assistant(vec![
                    ContentBlock::ToolCall(tool_call("call-a", "progress")),
                    ContentBlock::ToolCall(tool_call("call-b", "immediate")),
                ]),
            ),
            text_turn("done"),
        ],
    );
    let session = Rho::builder()
        .provider(provider)
        .event_capacity(event_capacity)
        .max_parallel_tools(NonZeroUsize::new(1).unwrap())
        .tool(ProgressBurstAsyncTool {
            name: "progress",
            reports: event_capacity.get() + 1,
        })
        .tool(ImmediateAsyncTool { name: "immediate" })
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();

    tokio::time::timeout(TEST_TIMEOUT, session.complete("start"))
        .await
        .expect("queued async startup deadlocked")
        .unwrap();
}

// Covers: the synchronous scheduler cannot overlap a detached job whose
// shared resource plan may conflict with a later exclusive plan.
// Owner: sdk orchestration
#[tokio::test(start_paused = true)]
async fn sync_batch_waits_for_detached_jobs() {
    let gate = Arc::new(Notify::new());
    let provider = ScriptedProvider::new(
        identity(),
        [
            ScriptedTurn::streaming(
                vec![async_accepted("call-async")],
                ModelResponse::Assistant(vec![
                    ContentBlock::ToolCall(tool_call("call-async", "async_tool")),
                    ContentBlock::ToolCall(tool_call("call-sync", "sync_tool")),
                ]),
            ),
            text_turn("done"),
        ],
    );
    let session = Rho::builder()
        .provider(provider)
        .tool(GatedAsyncTool {
            name: "async_tool",
            gate: Arc::clone(&gate),
            exclusive: false,
        })
        .tool(ImmediateSyncTool { name: "sync_tool" })
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let mut run = session.start(UserInput::text("start")).await.unwrap();

    loop {
        if matches!(
            next_event(&mut run).await,
            RunEvent::ToolStarted { ref call_id, execution: ToolExecution::Detached, .. } if call_id.as_str() == "call-async"
        ) {
            break;
        }
    }
    assert!(
        tokio::time::timeout(TEST_TIMEOUT, run.next_event())
            .await
            .is_err(),
        "synchronous tool started before the detached job released its resources"
    );

    gate.notify_one();
    tokio::time::timeout(TEST_TIMEOUT, run.outcome())
        .await
        .expect("run timed out")
        .unwrap();
}

// Covers: cancel while awaiting a detached job writes the interrupted result
// before the terminal commit.
// Owner: sdk orchestration
#[tokio::test]
async fn cancel_while_awaiting_interrupts_jobs() {
    let gate = Arc::new(Notify::new());
    let provider = ScriptedProvider::new(
        identity(),
        [async_call_turn("call-a", "slow"), text_turn("waiting")],
    );
    let runtime = Rho::builder()
        .provider(provider)
        .tool(GatedAsyncTool {
            name: "slow",
            gate: Arc::clone(&gate),
            exclusive: false,
        })
        .build()
        .unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let mut run = session.start(UserInput::text("start")).await.unwrap();

    loop {
        match next_event(&mut run).await {
            RunEvent::StepStarted { step: 2, .. } => break,
            RunEvent::Failed { message, .. } => panic!("run failed: {message}"),
            _ => {}
        }
    }
    // Step 2 is the text-only turn; AwaitJobs follows ModelCallCompleted.
    loop {
        match next_event(&mut run).await {
            RunEvent::ModelCallCompleted { .. } => break,
            RunEvent::Failed { message, .. } => panic!("run failed: {message}"),
            _ => {}
        }
    }
    run.cancel();
    let mut finished = 0usize;
    loop {
        match tokio::time::timeout(TEST_TIMEOUT, run.next_event()).await {
            Ok(Some(RunEvent::ToolFinished { ref call_id, .. }))
                if call_id.as_str() == "call-a" =>
            {
                finished += 1;
            }
            Ok(Some(RunEvent::Completed { .. }))
            | Ok(Some(RunEvent::Failed { .. }))
            | Ok(None)
            | Err(_) => break,
            Ok(Some(_)) => {}
        }
    }
    let outcome = tokio::time::timeout(TEST_TIMEOUT, run.outcome())
        .await
        .expect("cancelled run timed out");
    assert!(matches!(outcome, Err(Error::Cancelled)), "{outcome:?}");
    assert_eq!(finished, 1);
    assert_eq!(
        session
            .history()
            .into_iter()
            .filter_map(|message| match message {
                Message::ToolResult(result) => Some(Arc::unwrap_or_clone(result)),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec![ToolResult::interrupted("call-a")]
    );
}

struct PendingPrepareAsyncTool;

impl Tool for PendingPrepareAsyncTool {
    fn spec(&self) -> ToolSpec {
        tool_spec("slow")
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Async
    }

    fn prepare<'a>(
        &'a self,
        _invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async { pending().await })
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

// Covers: cancelling while one async call is preparing pairs every proposed call,
// including async and synchronous calls that have not started yet.
// Owner: sdk orchestration
#[tokio::test]
async fn cancel_while_async_tool_awaits_approval_pairs_the_batch() {
    let gate = Arc::new(Notify::new());
    let calls = [
        tool_call("call-a", "running"),
        tool_call("call-b", "slow"),
        tool_call("call-c", "slow"),
        tool_call("call-sync", "sync_tool"),
    ];
    let provider = ScriptedProvider::new(
        identity(),
        [ScriptedTurn::streaming(
            calls[..3]
                .iter()
                .map(|call| async_accepted(&call.id))
                .collect(),
            ModelResponse::Assistant(calls.iter().cloned().map(ContentBlock::ToolCall).collect()),
        )],
    );
    let session = Rho::builder()
        .provider(provider)
        .tool(GatedAsyncTool {
            name: "running",
            gate,
            exclusive: false,
        })
        .tool(PendingPrepareAsyncTool)
        .tool(ImmediateSyncTool { name: "sync_tool" })
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let mut run = session.start(UserInput::text("start")).await.unwrap();
    loop {
        match next_event(&mut run).await {
            RunEvent::ToolStarted {
                ref call_id,
                execution: ToolExecution::Detached,
                ..
            } if call_id.as_str() == "call-a" => break,
            RunEvent::Failed { message, .. } => panic!("run failed: {message}"),
            _ => {}
        }
    }
    run.cancel();
    let outcome = tokio::time::timeout(TEST_TIMEOUT, run.outcome())
        .await
        .expect("cancelled run timed out");
    assert!(matches!(outcome, Err(Error::Cancelled)), "{outcome:?}");
    let mut results = session
        .history()
        .into_iter()
        .filter_map(|message| match message {
            Message::ToolResult(result) => Some(Arc::unwrap_or_clone(result)),
            _ => None,
        })
        .collect::<Vec<_>>();
    results.sort_by(|left, right| left.id.cmp(&right.id));
    assert_eq!(
        results,
        calls
            .iter()
            .map(|call| ToolResult::interrupted(call.id.clone()))
            .collect::<Vec<_>>()
    );
}

/// An async tool whose start needs the host to approve reading a path.
struct ApprovalAsyncTool;

impl Tool for ApprovalAsyncTool {
    fn spec(&self) -> ToolSpec {
        tool_spec("approved")
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Async
    }

    fn prepare<'a>(
        &'a self,
        _invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async {
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [CapabilityRequest::read_path(
                    "/work/input",
                    PathScope::PrimaryWorkspace,
                    CapabilitySource::host_tool("approved"),
                )],
                Default::default(),
                |_context| Box::pin(async { Ok(ToolOutput::text("read")) }),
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

struct ApprovalPolicy;

impl WorkspacePolicy for ApprovalPolicy {
    fn evaluate(&self, _request: &CapabilityRequest) -> PolicyDecision {
        PolicyDecision::RequireApproval {
            reason: "test approval".into(),
        }
    }
}

// Covers: a host that withdraws a cancelled run's approvals may deny them
// after the cancel. An async call whose start waited on such an approval was
// interrupted, not denied: the run ends cancelled and the call's result is
// the interrupted one, not a capability denial.
// Owner: sdk orchestration
#[tokio::test]
async fn an_async_start_denied_after_the_cancel_is_interrupted() {
    let (approval_handler, mut approvals) =
        approval_channel(NonZeroUsize::new(1).expect("one is nonzero"));
    let session = Rho::builder()
        .provider(ScriptedProvider::new(
            identity(),
            [async_call_turn("call-a", "approved")],
        ))
        .tool(ApprovalAsyncTool)
        .workspace_policy(ApprovalPolicy)
        .approval_handler(approval_handler)
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let mut run = session.start(UserInput::text("start")).await.unwrap();
    let mut pending = tokio::time::timeout(TEST_TIMEOUT, approvals.recv())
        .await
        .expect("approval request timed out")
        .expect("approval request");
    run.cancel();
    pending
        .respond(ApprovalDecision::Deny {
            reason: "permission request cancelled".into(),
        })
        .unwrap();
    let outcome = tokio::time::timeout(TEST_TIMEOUT, run.outcome())
        .await
        .expect("cancelled run timed out");
    assert!(matches!(outcome, Err(Error::Cancelled)), "{outcome:?}");
    assert_eq!(
        tool_results_in(&session.history()),
        vec![ToolResult::interrupted("call-a")]
    );
}

// Covers: cancelling a foreground async wait pairs queued synchronous calls so
// the next user prompt cannot replay an unanswered call to the provider.
// Owner: sdk orchestration
#[tokio::test]
async fn cancel_before_sync_batch_pairs_calls_for_next_prompt() {
    for same_response in [true, false] {
        let async_call = tool_call("call-async", "async_tool");
        let sync_call = tool_call("call-sync", "sync_tool");
        let mut turns = if same_response {
            vec![ScriptedTurn::streaming(
                vec![async_accepted(&async_call.id)],
                ModelResponse::Assistant(vec![
                    ContentBlock::ToolCall(async_call.clone()),
                    ContentBlock::ToolCall(sync_call.clone()),
                ]),
            )]
        } else {
            vec![
                async_call_turn(&async_call.id, &async_call.name),
                ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                    sync_call.clone(),
                )])),
            ]
        };
        turns.push(text_turn("continued"));
        let provider = ScriptedProvider::new(identity(), turns);
        let session = Rho::builder()
            .provider(provider.clone())
            .tool(GatedAsyncTool {
                name: "async_tool",
                gate: Arc::new(Notify::new()),
                exclusive: false,
            })
            .tool(ImmediateSyncTool { name: "sync_tool" })
            .build()
            .unwrap()
            .session(SessionOptions::default())
            .await
            .unwrap();
        let mut run = session.start(UserInput::text("start")).await.unwrap();
        let mut step = 0;
        loop {
            match next_event(&mut run).await {
                RunEvent::StepStarted { step: current, .. } => step = current,
                RunEvent::ToolStarted {
                    execution: ToolExecution::Detached,
                    ..
                } if same_response => break,
                RunEvent::ModelCallCompleted { .. } if !same_response && step == 2 => break,
                RunEvent::Failed { message, .. } => panic!("run failed: {message}"),
                _ => {}
            }
        }
        run.cancel();
        let outcome = tokio::time::timeout(TEST_TIMEOUT, run.outcome())
            .await
            .expect("cancelled run timed out");
        assert!(matches!(outcome, Err(Error::Cancelled)), "{outcome:?}");

        let expected = [async_call, sync_call].map(|call| ToolResult::interrupted(call.id));
        let mut results = tool_results_in(&session.history());
        results.sort_by(|left, right| left.id.cmp(&right.id));
        assert_eq!(results, expected, "same_response={same_response}");

        let outcome = tokio::time::timeout(
            TEST_TIMEOUT,
            session
                .start(UserInput::text("continue"))
                .await
                .unwrap()
                .outcome(),
        )
        .await
        .expect("next prompt timed out")
        .unwrap();
        assert_eq!(outcome.stop_reason(), StopReason::EndTurn);
        let requests = provider.recorded_requests();
        let mut replayed = tool_results_in(&requests.last().unwrap().messages);
        replayed.sort_by(|left, right| left.id.cmp(&right.id));
        assert_eq!(replayed, expected);
    }
}

// Covers: exhausting the step budget with a still-pending async job interrupts
// it before MaxSteps commit.
// Owner: sdk orchestration
#[tokio::test]
async fn max_steps_with_pending_job_interrupts_before_commit() {
    let gate = Arc::new(Notify::new());
    let provider = ScriptedProvider::new(identity(), [async_call_turn("call-a", "slow")]);
    let session = Rho::builder()
        .provider(provider)
        .tool(GatedAsyncTool {
            name: "slow",
            gate,
            exclusive: false,
        })
        .max_steps(NonZeroUsize::new(1).unwrap())
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let mut run = session.start(UserInput::text("start")).await.unwrap();
    let mut finished = 0usize;
    loop {
        match next_event(&mut run).await {
            RunEvent::ToolFinished { ref call_id, .. } if call_id.as_str() == "call-a" => {
                finished += 1;
            }
            RunEvent::Completed { .. } => break,
            RunEvent::Failed { message, .. } => panic!("run failed: {message}"),
            _ => {}
        }
    }
    let outcome = run.outcome().await.unwrap();
    assert_eq!(outcome.stop_reason(), StopReason::MaxSteps);
    assert_eq!(finished, 1);
    assert_eq!(
        session
            .history()
            .into_iter()
            .filter_map(|message| match message {
                Message::ToolResult(result) => Some(Arc::unwrap_or_clone(result)),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec![ToolResult::interrupted("call-a")]
    );
}

// Covers: async execution requires both a provider marker and an Async tool
// declaration; either missing key stays on the sync path.
// Owner: sdk orchestration
#[tokio::test]
async fn provider_mark_without_async_declaration_runs_sync() {
    let cases = [
        ("marked + sync tool", true, false, "sync_tool"),
        ("unmarked + async tool", false, true, "async_tool"),
    ];
    for (name, marked, async_decl, tool_name) in cases {
        let provider = ScriptedProvider::new(
            identity(),
            [
                if marked {
                    ScriptedTurn::streaming(
                        vec![async_accepted("call-1")],
                        ModelResponse::Assistant(vec![ContentBlock::ToolCall(tool_call(
                            "call-1", tool_name,
                        ))]),
                    )
                } else {
                    ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                        tool_call("call-1", tool_name),
                    )]))
                },
                text_turn("done"),
            ],
        );
        let mut builder = Rho::builder().provider(provider.clone());
        builder = if async_decl {
            builder.tool(ImmediateAsyncTool { name: "async_tool" })
        } else {
            builder.tool(ImmediateSyncTool { name: "sync_tool" })
        };
        let session = builder
            .build()
            .unwrap()
            .session(SessionOptions::default())
            .await
            .unwrap();
        let mut run = session.start(UserInput::text("start")).await.unwrap();
        let mut detached = false;
        let mut finished_before_step_2 = false;
        let mut finished = false;
        loop {
            match next_event(&mut run).await {
                RunEvent::ToolStarted {
                    execution: ToolExecution::Detached,
                    ..
                } => detached = true,
                RunEvent::ToolFinished { .. } => {
                    finished = true;
                    finished_before_step_2 = true;
                }
                RunEvent::StepStarted { step: 2, .. } => {
                    assert!(finished, "{name}");
                    finished_before_step_2 = finished;
                }
                RunEvent::Completed { .. } => break,
                RunEvent::Failed { message, .. } => panic!("{name}: {message}"),
                _ => {}
            }
        }
        assert!(!detached, "{name}");
        assert!(finished_before_step_2, "{name}");
        let requests = provider.recorded_requests();
        assert_eq!(requests.len(), 2, "{name}");
        assert!(
            matches!(
                requests[1].messages.last(),
                Some(Message::ToolResult(result)) if result.id == "call-1"
            ),
            "{name}"
        );
    }
}

// Covers: an async-declared tool with an exclusive plan fails that call and
// the run continues.
// Owner: sdk orchestration
#[tokio::test]
async fn async_tool_with_exclusive_plan_fails_that_call() {
    let provider = ScriptedProvider::new(
        identity(),
        [
            async_call_turn("call-a", "exclusive"),
            text_turn("recovered"),
        ],
    );
    let session = Rho::builder()
        .provider(provider.clone())
        .tool(GatedAsyncTool {
            name: "exclusive",
            gate: Arc::new(Notify::new()),
            exclusive: true,
        })
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let outcome = tokio::time::timeout(TEST_TIMEOUT, session.complete("start"))
        .await
        .expect("run timed out")
        .unwrap();
    assert_eq!(outcome.stop_reason(), StopReason::EndTurn);
    let requests = provider.recorded_requests();
    assert_eq!(requests.len(), 2);
    match requests[1].messages.last() {
        Some(Message::ToolResult(result)) => {
            assert_eq!(result.id, "call-a");
            assert!(result.is_failure());
        }
        other => panic!("expected failed tool result, got {other:?}"),
    }
}

// Covers: a steer that arrives while awaiting detached jobs is applied at that
// boundary before the next model request.
// Owner: sdk orchestration
#[tokio::test]
async fn steer_during_await_jobs_applies_at_boundary() {
    let gate = Arc::new(Notify::new());
    let provider = ScriptedProvider::new(
        identity(),
        [
            async_call_turn("call-a", "slow"),
            text_turn("waiting"),
            text_turn("steered"),
            text_turn("done"),
        ],
    );
    let session = Rho::builder()
        .provider(provider.clone())
        .tool(GatedAsyncTool {
            name: "slow",
            gate: Arc::clone(&gate),
            exclusive: false,
        })
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let mut run = session.start(UserInput::text("start")).await.unwrap();
    loop {
        match next_event(&mut run).await {
            RunEvent::ModelCallCompleted { .. } => {
                // After the second model call the loop is in AwaitJobs.
                if provider.recorded_requests().len() == 2 {
                    run.steer(UserInput::text("nudge")).await.unwrap();
                    gate.notify_one();
                }
            }
            RunEvent::Completed { .. } => break,
            RunEvent::Failed { message, .. } => panic!("run failed: {message}"),
            _ => {}
        }
    }
    let requests = provider.recorded_requests();
    assert!(requests.len() >= 3);
    let last = &requests[requests.len() - 1].messages;
    assert!(
        last.iter().any(|message| matches!(
            message,
            Message::User(content) if **content == [ContentBlock::Text("nudge".into())]
        )),
        "steering missing from last request: {last:?}"
    );
    assert!(
        last.iter()
            .any(|message| matches!(message, Message::ToolResult(result) if result.id == "call-a")),
        "tool result missing from last request: {last:?}"
    );
}

/// Replaces the first compacted history with one summary, then keeps history.
#[derive(Clone, Default)]
struct SummarizeOnceCompactor(Arc<Mutex<Vec<Vec<Message>>>>);

impl crate::Compactor for SummarizeOnceCompactor {
    fn compact<'a>(&'a self, request: crate::CompactionRequest) -> crate::CompactionFuture<'a> {
        let mut requests = self.0.lock().unwrap();
        requests.push(request.messages().to_vec());
        let output = if requests.len() == 1 {
            vec![Message::user_text("summary")]
        } else {
            request.messages().to_vec()
        };
        Box::pin(async move { crate::CompactionOutput::new(output) })
    }
}

// Covers: automatic compaction while async jobs run rewrites only the prefix
// before the earliest running call, never recompacts that prefix while the
// same jobs run, and late results still pair with their calls.
// Owner: sdk orchestration
#[tokio::test]
async fn pending_jobs_compact_prefix_once_and_keep_calls_paired() {
    let gates = [(); 3].map(|()| Arc::new(Notify::new()));
    let provider = ScriptedProvider::new(
        identity(),
        [
            text_turn("ok"),
            async_call_turn("call-a", "slow_a"),
            async_call_turn("call-b", "slow_b"),
            async_call_turn("call-c", "slow_c"),
            text_turn("waiting"),
            text_turn("done"),
            text_turn("done"),
            text_turn("done"),
            text_turn("done"),
        ],
    );
    let compactor = SummarizeOnceCompactor::default();
    let mut builder = Rho::builder()
        .provider(provider.clone())
        .compactor(compactor.clone())
        .compaction_policy(crate::CompactionPolicy::after_messages(
            NonZeroUsize::new(4).unwrap(),
        ))
        .max_parallel_tools(NonZeroUsize::new(3).unwrap());
    for (name, gate) in ["slow_a", "slow_b", "slow_c"].into_iter().zip(&gates) {
        builder = builder.tool(GatedAsyncTool {
            name,
            gate: Arc::clone(gate),
            exclusive: false,
        });
    }
    let session = builder
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    session
        .start(UserInput::text("warmup"))
        .await
        .unwrap()
        .outcome()
        .await
        .unwrap();
    let mut prefix = session.history();
    prefix.push(Message::user_text("start"));

    let mut run = session.start(UserInput::text("start")).await.unwrap();
    let mut compactions_while_pending = 0;
    let mut gated_decision = None;
    loop {
        match next_event(&mut run).await {
            RunEvent::CompactionStarted { .. } if gated_decision.is_none() => {
                compactions_while_pending += 1;
            }
            // After the fourth request the run can only wait on the gated
            // jobs, so no later decision can race this read.
            RunEvent::StepStarted { step: 4, .. } => {
                let decision = session.last_compaction_decision().unwrap();
                gated_decision = Some((decision.skip_reason(), decision.extent()));
                gates.iter().for_each(|gate| gate.notify_one());
            }
            RunEvent::Completed { .. } => break,
            RunEvent::Failed { message, .. } => panic!("run failed: {message}"),
            _ => {}
        }
    }
    assert_eq!(compactions_while_pending, 1);
    assert_eq!(compactor.0.lock().unwrap()[0], prefix);
    assert_eq!(
        gated_decision,
        Some((
            Some(crate::CompactionSkipReason::PendingAsyncTools),
            crate::CompactionExtent::BeforePendingAsyncTools
        ))
    );

    let requests = provider.recorded_requests();
    let call_a = session
        .history()
        .into_iter()
        .find(|message| {
            message.completed_assistant_content()
                == Some(
                    &[ContentBlock::ToolCall(accepted_async_call(
                        "call-a", "slow_a",
                    ))][..],
                )
        })
        .unwrap();
    assert_eq!(
        requests[2].messages,
        vec![Message::user_text("summary"), call_a]
    );
    // Every result in the final request follows its own call.
    let last = &requests.last().unwrap().messages;
    for id in ["call-a", "call-b", "call-c"] {
        let call = last.iter().position(|message| {
            message
                .completed_assistant_content()
                .is_some_and(|content| {
                    content
                        .iter()
                        .any(|block| matches!(block, ContentBlock::ToolCall(call) if call.id == id))
                })
        });
        let result = last
            .iter()
            .position(|message| matches!(message, Message::ToolResult(result) if result.id == id));
        assert!(
            matches!((call, result), (Some(call), Some(result)) if call < result),
            "{id} unpaired in {last:?}"
        );
    }
}

// Covers: a context-overflow rejection while an async job runs compacts only
// the prefix before the running call, so the retry and the late result stay
// paired instead of failing the run or orphaning the result.
// Owner: sdk orchestration
#[tokio::test]
async fn overflow_with_pending_job_compacts_prefix_and_retries() {
    let gate = Arc::new(Notify::new());
    let provider = ScriptedProvider::new(
        identity(),
        [
            text_turn("ok"),
            async_call_turn("call-a", "slow"),
            ScriptedTurn::failed(crate::ProviderError::new(
                crate::ProviderErrorKind::ContextOverflow,
                "request exceeds the model context window",
                crate::Retryability::Permanent,
            )),
            text_turn("waiting"),
            text_turn("done"),
        ],
    );
    let compactor = SummarizeOnceCompactor::default();
    let session = Rho::builder()
        .provider(provider.clone())
        .tool(GatedAsyncTool {
            name: "slow",
            gate: Arc::clone(&gate),
            exclusive: false,
        })
        .compactor(compactor.clone())
        // Never due on its own, so only overflow recovery compacts.
        .compaction_policy(crate::CompactionPolicy::after_messages(NonZeroUsize::MAX))
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    session
        .start(UserInput::text("warmup"))
        .await
        .unwrap()
        .outcome()
        .await
        .unwrap();
    let mut prefix = session.history();
    prefix.push(Message::user_text("start"));

    let mut run = session.start(UserInput::text("start")).await.unwrap();
    loop {
        match next_event(&mut run).await {
            RunEvent::CompactionCompleted { .. } => gate.notify_one(),
            RunEvent::Completed { .. } => break,
            RunEvent::Failed { message, .. } => panic!("run failed: {message}"),
            _ => {}
        }
    }
    assert_eq!(compactor.0.lock().unwrap().clone(), vec![prefix]);
    let history = session.history();
    let requests = provider.recorded_requests();
    assert_eq!(
        requests[3].messages,
        vec![Message::user_text("summary"), history[1].clone()]
    );
    assert_eq!(
        history[1].completed_assistant_content(),
        Some(
            &[ContentBlock::ToolCall(accepted_async_call(
                "call-a", "slow"
            ))][..]
        )
    );
    assert_eq!(requests[4].messages[1..], history[1..4]);
    assert_eq!(
        history[3],
        Message::ToolResult(ToolResult::succeeded("call-a", "slow done").into())
    );
}
