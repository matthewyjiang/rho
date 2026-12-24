use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};

use pretty_assertions::assert_eq;
use serde_json::json;

use crate::{
    approval_channel,
    hooks::{
        testing::RecordingObserver, HookDecision, HookEventKind, HookGateFuture, HookHostLabels,
        PreToolUseGate, PreToolUseRequest,
    },
    model::ToolSpec,
    tool::{
        tool_progress_channel, PreparedToolInvocation, Tool, ToolContext, ToolError, ToolErrorKind,
        ToolFuture, ToolInvocation, ToolMetadata, ToolOutput, ToolPreparationContext,
        ToolPrepareFuture, ToolProgress,
    },
    ApprovalAuditDecision, ApprovalDecision, ApprovalFuture, ApprovalHandler, ApprovalRequest,
    AuthorizationDenialKind, CapabilityRequest, CapabilitySource, Error, HostChoice,
    HostInputRequest, HostInputResponse, HostQuestion, PathScope, PolicyDecision, SelectionMode,
    ToolHost, ToolHostCall, ToolHostEvent, WorkspacePolicy,
};

struct CompletingCancellationTool {
    started: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    cleanup_timeout: std::time::Duration,
    finish_cleanup: bool,
    cleanup_progress: usize,
}

impl Tool for CompletingCancellationTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "complete_cancel".into(),
            description: "complete bounded cancellation cleanup".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn prepare<'a>(
        &'a self,
        _invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async move {
            let started = self.started.lock().unwrap().take();
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [],
                ToolMetadata::new(),
                move |context| {
                    Box::pin(async move {
                        if let Some(started) = started {
                            let _ = started.send(());
                        }
                        context.cancellation().cancelled().await;
                        for _ in 0..self.cleanup_progress {
                            context.progress().send(ToolProgress::new("cleaning")).await;
                        }
                        if !self.finish_cleanup {
                            std::future::pending::<()>().await;
                        }
                        Ok(ToolOutput::text("cleanup complete"))
                    })
                },
            )
            .complete_after_cancellation(self.cleanup_timeout))
        })
    }
}

// Covers: an opted-in prepared tool must return its typed result after it
// observes cancellation instead of having its cleanup future dropped, even
// when cleanup reports more progress than the progress channel holds.
// Owner: SDK ToolHost cancellation orchestration.
#[tokio::test(start_paused = true)]
async fn cancellation_can_complete_an_authorized_tool_future() {
    let (started, ready) = tokio::sync::oneshot::channel();
    let host = ToolHost::builder()
        .tool(CompletingCancellationTool {
            started: Mutex::new(Some(started)),
            cleanup_timeout: std::time::Duration::from_secs(60),
            finish_cleanup: true,
            cleanup_progress: 3,
        })
        .event_capacity(NonZeroUsize::new(1).unwrap())
        .build()
        .unwrap();
    let mut run = host
        .start(ToolHostCall::new("complete_cancel", json!({})))
        .unwrap();
    ready.await.unwrap();

    run.cancel();

    assert_eq!(run.outcome().await.unwrap().content(), "cleanup complete");
}

// Covers: an opted-in tool that does not finish cleanup must still resolve its
// host outcome at the explicit cleanup deadline.
// Owner: SDK ToolHost cancellation orchestration.
#[tokio::test]
async fn cancellation_cleanup_deadline_resolves_the_host_run() {
    let (started, ready) = tokio::sync::oneshot::channel();
    let host = ToolHost::builder()
        .tool(CompletingCancellationTool {
            started: Mutex::new(Some(started)),
            cleanup_timeout: std::time::Duration::ZERO,
            finish_cleanup: false,
            cleanup_progress: 0,
        })
        .build()
        .unwrap();
    let mut run = host
        .start(ToolHostCall::new("complete_cancel", json!({})))
        .unwrap();
    ready.await.unwrap();

    run.cancel();

    let error = run.outcome().await.unwrap_err();
    let crate::Error::Tool(error) = error else {
        panic!("expected a tool error");
    };
    assert_eq!(
        (error.kind(), error.message()),
        (
            ToolErrorKind::Cancelled,
            "tool cancellation cleanup exceeded 0ns"
        )
    );
}

struct BlockedProgressCancellationTool {
    progress_blocked: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

impl Tool for BlockedProgressCancellationTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "blocked_progress_cancel".into(),
            description: "complete cancellation while progress delivery is blocked".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn prepare<'a>(
        &'a self,
        _invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async move {
            let progress_blocked = self.progress_blocked.lock().unwrap().take();
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [],
                ToolMetadata::new(),
                move |context| {
                    Box::pin(async move {
                        let progress = context.progress().clone();
                        let progress_task = tokio::spawn(async move {
                            for text in ["first", "second", "third"] {
                                progress.send(ToolProgress::new(text)).await;
                            }
                            if let Some(progress_blocked) = progress_blocked {
                                let _ = progress_blocked.send(());
                            }
                        });
                        context.cancellation().cancelled().await;
                        progress_task.await.expect("progress producer task");
                        Ok(ToolOutput::text("cleanup complete"))
                    })
                },
            )
            .complete_after_cancellation(std::time::Duration::from_secs(1)))
        })
    }
}

// Covers: cancellation during blocked event delivery must preserve a bounded
// cleanup result from a tool that opted in to completion.
// Owner: SDK ToolHost cancellation orchestration.
#[tokio::test(start_paused = true)]
async fn cancellation_during_blocked_event_delivery_can_complete() {
    let (progress_blocked, ready) = tokio::sync::oneshot::channel();
    let host = ToolHost::builder()
        .tool(BlockedProgressCancellationTool {
            progress_blocked: Mutex::new(Some(progress_blocked)),
        })
        .event_capacity(NonZeroUsize::new(1).unwrap())
        .build()
        .unwrap();
    let mut run = host
        .start(ToolHostCall::new("blocked_progress_cancel", json!({})))
        .unwrap();
    ready.await.unwrap();

    run.cancel();

    assert_eq!(run.outcome().await.unwrap().content(), "cleanup complete");
}

#[derive(Clone)]
struct OrderedPolicy {
    order: Arc<Mutex<Vec<&'static str>>>,
}

impl WorkspacePolicy for OrderedPolicy {
    fn evaluate(&self, _request: &CapabilityRequest) -> PolicyDecision {
        self.order.lock().unwrap().push("policy");
        PolicyDecision::RequireApproval {
            reason: "test approval".into(),
        }
    }
}

struct OrderedGate {
    order: Arc<Mutex<Vec<&'static str>>>,
    decision: HookDecision,
    requests: Arc<Mutex<Vec<crate::hooks::HookEnvelope>>>,
}

impl PreToolUseGate for OrderedGate {
    fn evaluate(&self, request: PreToolUseRequest) -> HookGateFuture<'_> {
        self.order.lock().unwrap().push("hook");
        self.requests
            .lock()
            .unwrap()
            .push(request.envelope().clone());
        Box::pin(std::future::ready(self.decision.clone()))
    }
}

struct OrderedApproval {
    order: Arc<Mutex<Vec<&'static str>>>,
    decision: ApprovalDecision,
}

impl ApprovalHandler for OrderedApproval {
    fn request<'a>(&'a self, _request: ApprovalRequest) -> ApprovalFuture<'a> {
        self.order.lock().unwrap().push("approval");
        Box::pin(std::future::ready(self.decision.clone()))
    }
}

struct AuthorizingTool {
    order: Arc<Mutex<Vec<&'static str>>>,
}

impl Tool for AuthorizingTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "host_exec".into(),
            description: "authorize one host operation".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let path = invocation
                .arguments()
                .get("path")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("/work/input");
            context.authorize(capability(path)).await.map_err(|error| {
                if matches!(error.kind(), AuthorizationDenialKind::Cancelled) {
                    ToolError::cancelled()
                } else {
                    ToolError::policy_denied(&error)
                }
            })?;
            self.order.lock().unwrap().push("execution");
            Ok(ToolOutput::text("done"))
        })
    }
}

fn capability(path: &str) -> CapabilityRequest {
    CapabilityRequest::read_path(
        path,
        PathScope::PrimaryWorkspace,
        CapabilitySource::host_tool("host_exec"),
    )
}

fn call() -> ToolHostCall {
    ToolHostCall::new("host_exec", json!({"input": "value"}))
}

// Covers: a host tool must not bypass or reorder any authorization stage when no provider exists.
// Owner: SDK ToolHost authorization orchestration.
#[tokio::test]
async fn provider_free_call_preserves_authorization_order_and_hook_pairing() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let observer = Arc::new(RecordingObserver::default());
    let gate_requests = Arc::new(Mutex::new(Vec::new()));
    let host = ToolHost::builder()
        .tool(AuthorizingTool {
            order: Arc::clone(&order),
        })
        .workspace_policy(OrderedPolicy {
            order: Arc::clone(&order),
        })
        .pre_tool_gate_shared(Arc::new(OrderedGate {
            order: Arc::clone(&order),
            decision: HookDecision::Continue,
            requests: Arc::clone(&gate_requests),
        }))
        .approval_handler(OrderedApproval {
            order: Arc::clone(&order),
            decision: ApprovalDecision::AllowOnce,
        })
        .hook_observer_shared(observer.clone())
        .hook_host_labels(
            HookHostLabels::new()
                .label("run", "host-run")
                .label("node", "build"),
        )
        .build()
        .unwrap();

    let output = host.invoke(call()).await.unwrap();

    assert_eq!(output.content(), "done");
    assert_eq!(
        *order.lock().unwrap(),
        vec!["policy", "hook", "approval", "execution"]
    );
    let gate_requests = gate_requests.lock().unwrap();
    let events = observer.envelopes();
    assert_eq!(
        (gate_requests[0].event(), events[0].event()),
        (HookEventKind::BeforeToolUse, HookEventKind::AfterToolUse)
    );
    assert_eq!(gate_requests[0].host_labels().get("run"), Some("host-run"));
    assert_eq!(events[0].host_labels().get("node"), Some("build"));
    let after = serde_json::to_value(&events[0]).unwrap()["payload"].clone();
    assert_eq!(after["capability"]["operation"], json!("read_path"));
    assert_eq!(after["capability"]["path"], json!("/work/input"));
}

// Covers: a deny-only hook must stop a host call before approval and execution.
// Owner: SDK ToolHost authorization orchestration.
#[tokio::test]
async fn hook_denial_stops_before_approval() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let host = ToolHost::builder()
        .tool(AuthorizingTool {
            order: Arc::clone(&order),
        })
        .workspace_policy(OrderedPolicy {
            order: Arc::clone(&order),
        })
        .pre_tool_gate_shared(Arc::new(OrderedGate {
            order: Arc::clone(&order),
            decision: HookDecision::deny("blocked by test hook"),
            requests: Arc::default(),
        }))
        .approval_handler(OrderedApproval {
            order: Arc::clone(&order),
            decision: ApprovalDecision::AllowOnce,
        })
        .build()
        .unwrap();

    let error = host.invoke(call()).await.unwrap_err();

    assert!(matches!(
        error,
        Error::Tool(ref error) if error.kind() == ToolErrorKind::PolicyDenied
    ));
    assert_eq!(*order.lock().unwrap(), vec!["policy", "hook"]);
    assert_eq!(
        host.approval_audit()
            .iter()
            .map(|record| record.decision())
            .collect::<Vec<_>>(),
        vec![ApprovalAuditDecision::DeniedByHook]
    );
}

// Covers: host denial must stop a provider-free tool before execution.
// Owner: SDK ToolHost authorization orchestration.
#[tokio::test]
async fn host_denial_stops_before_execution() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let host = ToolHost::builder()
        .tool(AuthorizingTool {
            order: Arc::clone(&order),
        })
        .workspace_policy(OrderedPolicy {
            order: Arc::clone(&order),
        })
        .approval_handler(OrderedApproval {
            order: Arc::clone(&order),
            decision: ApprovalDecision::Deny {
                reason: "denied by test host".into(),
            },
        })
        .build()
        .unwrap();

    let error = host.invoke(call()).await.unwrap_err();

    assert!(matches!(
        error,
        Error::Tool(ref error) if error.kind() == ToolErrorKind::PolicyDenied
    ));
    assert_eq!(*order.lock().unwrap(), vec!["policy", "approval"]);
    assert_eq!(
        host.approval_audit()
            .iter()
            .map(|record| record.decision())
            .collect::<Vec<_>>(),
        vec![ApprovalAuditDecision::DeniedByHost]
    );
}

// Covers: cancelling while approval waits must stop before execution and
// record cancellation, also when the host then answers the approval with a
// denial, as a host withdrawing a cancelled run's approvals does: the call
// was interrupted, not denied.
// Owner: SDK ToolHost cancellation and approval orchestration.
#[tokio::test]
async fn cancellation_interrupts_a_pending_approval() {
    let cases = [
        ("cancel only", None),
        (
            "cancel, then the host denies",
            Some(ApprovalDecision::Deny {
                reason: "permission request cancelled".into(),
            }),
        ),
    ];
    for (label, answer) in cases {
        let order = Arc::new(Mutex::new(Vec::new()));
        let (approval_handler, mut approvals) =
            approval_channel(NonZeroUsize::new(1).expect("one is nonzero"));
        let host = ToolHost::builder()
            .tool(AuthorizingTool {
                order: Arc::clone(&order),
            })
            .workspace_policy(OrderedPolicy {
                order: Arc::clone(&order),
            })
            .approval_handler(approval_handler)
            .build()
            .unwrap();
        let mut run = host.start(call()).unwrap();

        let mut pending = approvals.recv().await.expect("approval request");
        assert_eq!(pending.request().tool_call_id(), Some(run.call_id()));
        run.cancel();
        if let Some(answer) = answer {
            pending.respond(answer).unwrap();
        }
        let error = run.outcome().await.unwrap_err();

        assert!(
            matches!(
                error,
                Error::Tool(ref error) if error.kind() == ToolErrorKind::Cancelled
            ),
            "{label}: unexpected error: {error:?}"
        );
        assert_eq!(*order.lock().unwrap(), vec!["policy"]);
        assert_eq!(
            host.approval_audit()
                .iter()
                .map(|record| record.decision())
                .collect::<Vec<_>>(),
            vec![ApprovalAuditDecision::Cancelled],
            "{label}"
        );
    }
}

struct InteractiveTool;

impl Tool for InteractiveTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "interactive".into(),
            description: "report progress and ask one question".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            context.progress().send(ToolProgress::new("ready")).await;
            let question = HostQuestion::new(
                "choice",
                "Continue?",
                vec![HostChoice::new("yes", "Yes")],
                SelectionMode::One,
            )
            .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
            let request = HostInputRequest::questionnaire("Confirm", vec![question])
                .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
            let response = context
                .request_host_input(request)
                .await
                .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
            Ok(ToolOutput::text(response.answers()["choice"].join(",")))
        })
    }
}

// Covers: provider-free tools must retain progress and typed host-input interaction.
// Owner: SDK ToolHost event boundary.
#[tokio::test]
async fn call_emits_progress_and_accepts_host_input() {
    let host = ToolHost::builder().tool(InteractiveTool).build().unwrap();
    let mut run = host
        .start(ToolHostCall::new("interactive", json!({})))
        .unwrap();

    let ToolHostEvent::Progress(progress) = run.next_event().await.unwrap() else {
        panic!("first event must be progress")
    };
    assert_eq!(progress.message(), "ready");
    let ToolHostEvent::HostInputRequested(mut pending) = run.next_event().await.unwrap() else {
        panic!("second event must request host input")
    };
    pending
        .respond(HostInputResponse::new().answer("choice", ["yes"]))
        .unwrap();

    assert_eq!(run.outcome().await.unwrap().content(), "yes");
}

/// A tool only a person may start: a model's call starts nothing; a
/// person's asks one question and reports the answer, or the refusal.
struct PersonStartedTool;

impl Tool for PersonStartedTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "person_started".into(),
            description: "start only for a person, then ask one question".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            if context.invocation_source() == crate::tool::ToolInvocationSource::Model {
                return Ok(ToolOutput::text("held: a model started it"));
            }
            let question = HostQuestion::new(
                "choice",
                "Continue?",
                vec![HostChoice::new("yes", "Yes")],
                SelectionMode::One,
            )
            .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
            let request = HostInputRequest::questionnaire("Confirm", vec![question])
                .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
            match context.request_host_input(request).await {
                Ok(response) => Ok(ToolOutput::text(response.answers()["choice"].join(","))),
                Err(Error::HostInputRefused { refusal }) => {
                    Ok(ToolOutput::text(format!("refused: {refusal:?}")))
                }
                Err(error) => Err(ToolError::new(ToolErrorKind::Execution, error.to_string())),
            }
        })
    }
}

/// Runs [`PersonStartedTool`] once on `host`, answering its question with
/// `answer`, and returns what the tool reported.
async fn run_person_started(
    host: &ToolHost,
    answer: impl Fn(&mut crate::PendingToolHostInput),
) -> String {
    let mut run = host
        .start(ToolHostCall::new("person_started", json!({})))
        .unwrap();
    while let Some(event) = run.next_event().await {
        if let ToolHostEvent::HostInputRequested(mut pending) = event {
            answer(&mut pending);
        }
    }
    run.outcome().await.unwrap().content().to_owned()
}

fn respond_yes(pending: &mut crate::PendingToolHostInput) {
    pending
        .respond(HostInputResponse::new().answer("choice", ["yes"]))
        .unwrap();
}

// Covers: a host that says its calls came from a model makes its tools hold
// back what only a person may start; unset, calls come from the host.
// Owner: SDK ToolHost invocation source.
#[tokio::test]
async fn host_invocation_source_reaches_the_tool() {
    use crate::tool::ToolInvocationSource;

    let cases = [
        (
            Some(ToolInvocationSource::Model),
            "held: a model started it",
        ),
        (Some(ToolInvocationSource::Host), "yes"),
        (None, "yes"),
    ];
    for (source, expected) in cases {
        let mut builder = ToolHost::builder().tool(PersonStartedTool);
        if let Some(source) = source {
            builder = builder.invocation_source(source);
        }
        let host = builder.build().unwrap();

        assert_eq!(
            run_person_started(&host, respond_yes).await,
            expected,
            "{source:?}"
        );
    }
}

// Covers: a host's refusal of a tool's question reaches the tool as
// `HostInputRefused`, not as a dropped request.
// Owner: SDK ToolHost host-input answers.
#[tokio::test]
async fn host_input_refusal_reaches_the_tool() {
    let host = ToolHost::builder().tool(PersonStartedTool).build().unwrap();

    let reported = run_person_started(&host, |pending| {
        pending.refuse(crate::HostInputRefusal::Declined).unwrap();
    })
    .await;

    assert_eq!(reported, "refused: Declined");
}

// Covers: children retain the parent's gate, audit, hook identity, and approval conversation.
// Owner: SDK child-host authorization.
#[tokio::test]
async fn child_host_inherits_live_history_and_session_identity() {
    struct ContextApproval(Mutex<Vec<(crate::SessionId, Vec<crate::model::Message>)>>);
    impl ApprovalHandler for ContextApproval {
        fn reads_live_history(&self) -> bool {
            true
        }
        fn request<'a>(&'a self, request: ApprovalRequest) -> ApprovalFuture<'a> {
            self.0.lock().unwrap().push((
                request.context().session_id().clone(),
                request.context().history().to_vec(),
            ));
            Box::pin(std::future::ready(ApprovalDecision::AllowOnce))
        }
    }
    for decision in [HookDecision::Continue, HookDecision::deny("parent gate")] {
        let allowed = decision == HookDecision::Continue;
        let approval = Arc::new(ContextApproval(Mutex::default()));
        let session_id = crate::SessionId::new();
        let history = vec![crate::model::Message::user_text("parent conversation")];
        let order = Arc::default();
        let observer = Arc::new(RecordingObserver::default());
        let run_id = crate::RunId::new();
        let authorization = crate::workspace::AuthorizationServices::new(
            Arc::new(OrderedPolicy {
                order: Arc::clone(&order),
            }),
            approval.clone(),
            Arc::default(),
            Arc::default(),
            crate::hooks::HookWiring::new(
                Some(observer.clone()),
                Some(Arc::new(OrderedGate {
                    order: Arc::clone(&order),
                    decision,
                    requests: Arc::default(),
                })),
                Default::default(),
                Default::default(),
            ),
            crate::workspace::AuthorizationScope {
                session_id: session_id.clone(),
                run_id: Some(run_id.clone()),
                live_history: Some(Arc::new({
                    let history = history.clone();
                    move || history.clone()
                })),
                ..Default::default()
            },
        );
        let (progress, _receiver) = crate::tool::tool_progress_channel(NonZeroUsize::MIN);
        let context = ToolContext::with_security(
            None,
            Arc::new(authorization),
            crate::CancellationToken::new(),
            progress,
        );
        let child = ToolHost::child_builder(&context)
            .tool(AuthorizingTool { order })
            .build()
            .unwrap();
        assert_eq!(child.session_id(), &session_id);
        assert_eq!(child.invoke(call()).await.is_ok(), allowed);
        assert_eq!(
            context
                .authorization()
                .audit()
                .snapshot()
                .iter()
                .map(|entry| entry.decision())
                .collect::<Vec<_>>(),
            vec![if allowed {
                ApprovalAuditDecision::AllowedOnce
            } else {
                ApprovalAuditDecision::DeniedByHook
            }]
        );
        assert_eq!(
            *approval.0.lock().unwrap(),
            if allowed {
                vec![(session_id.clone(), history)]
            } else {
                vec![]
            }
        );
        assert_eq!(
            observer
                .envelopes()
                .iter()
                .map(|event| (
                    event.identity().session_id.clone(),
                    event.identity().run_id.clone(),
                ))
                .collect::<Vec<_>>(),
            vec![(Some(session_id), Some(run_id))]
        );
    }
}

struct NestedProvenanceTool {
    seen: Arc<
        Mutex<
            Vec<(
                crate::tool::ToolInvocationSource,
                crate::tool::ToolInvocationSource,
            )>,
        >,
    >,
    depth: usize,
}

impl Tool for NestedProvenanceTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "nested_provenance".into(),
            description: "record nested invocation provenance".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            self.seen
                .lock()
                .unwrap()
                .push((invocation.source(), context.invocation_source()));
            if self.depth == 0 {
                return Ok(ToolOutput::text("recorded"));
            }
            ToolHost::child_builder(&context)
                .tool(Self {
                    seen: Arc::clone(&self.seen),
                    depth: self.depth - 1,
                })
                .build()
                .unwrap()
                .invoke(ToolHostCall::new("nested_provenance", json!({})))
                .await
                .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))
        })
    }
}

// Covers: model-originated nested calls cannot become trusted host invocations.
// Owner: SDK child-host provenance; standalone hosts must still use Host.
#[tokio::test]
async fn child_host_preserves_model_provenance_through_nesting() {
    use crate::tool::ToolInvocationSource;

    for source in [ToolInvocationSource::Model, ToolInvocationSource::Host] {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let tool = NestedProvenanceTool {
            seen: Arc::clone(&seen),
            depth: 1,
        };
        let host = match source {
            ToolInvocationSource::Model => {
                let (progress, _receiver) = tool_progress_channel(NonZeroUsize::MIN);
                let parent = ToolContext::new(None, crate::CancellationToken::new(), progress)
                    .with_invocation_source(source);
                ToolHost::child_builder(&parent).tool(tool).build().unwrap()
            }
            ToolInvocationSource::Host => ToolHost::builder().tool(tool).build().unwrap(),
        };
        host.invoke(ToolHostCall::new("nested_provenance", json!({})))
            .await
            .unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![(source, source); 2]);
    }
}

// Drive the real host worker by explicit polling, without task-scheduling races.
fn scheduled_worker(
    host: &ToolHost,
) -> (
    crate::tool_host::ToolHostFuture<'static>,
    tokio::sync::mpsc::Receiver<ToolHostEvent>,
) {
    let call = ToolHostCall::new("interactive", json!({}));
    let cancellation = crate::CancellationToken::new();
    let (events, receiver) = tokio::sync::mpsc::channel(host.core.event_capacity.get());
    let (progress, progress_receiver) = tool_progress_channel(host.core.event_capacity);
    let (host_input, host_input_receiver) =
        crate::host_input::channel(host.core.event_capacity.get(), cancellation.clone());
    let context =
        ToolContext::new(None, cancellation.clone(), progress).with_host_input(host_input);
    let worker = Box::pin(
        crate::tool::ToolHostWorker {
            core: Arc::clone(&host.core),
            tool: host.core.tools.get("interactive").unwrap(),
            call,
            context,
            cancellation,
            events,
            progress: progress_receiver,
            host_input: host_input_receiver,
        }
        .run(),
    );
    (worker, receiver)
}

// Covers: two exclusive child-host calls cannot overlap; the worker holds its permit.
// Owner: SDK ToolHost worker admission wiring.
#[tokio::test]
async fn child_host_serializes_exclusive_calls() {
    use std::task::{Context, Poll, Waker};
    use tokio::sync::mpsc::error::TryRecvError;

    let (progress, _receiver) = tool_progress_channel(NonZeroUsize::MIN);
    let parent = ToolContext::new(None, crate::CancellationToken::new(), progress);
    let host = ToolHost::child_builder(&parent)
        .tool(InteractiveTool)
        .build()
        .unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let (mut first, mut first_events) = scheduled_worker(&host);
    let (mut second, mut second_events) = scheduled_worker(&host);
    // One poll enters execution; the next forwards its progress event.
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(first_events.try_recv().is_ok());
    assert!(second.as_mut().poll(&mut cx).is_pending());
    assert!(second.as_mut().poll(&mut cx).is_pending());
    assert_eq!(second_events.try_recv().unwrap_err(), TryRecvError::Empty);
    let ToolHostEvent::HostInputRequested(mut pending) = first_events.try_recv().unwrap() else {
        panic!("first call must be waiting for host input");
    };
    pending
        .respond(HostInputResponse::new().answer("choice", ["yes"]))
        .unwrap();
    assert!(matches!(first.as_mut().poll(&mut cx), Poll::Ready(Ok(_))));
    assert!(second.as_mut().poll(&mut cx).is_pending());
    assert!(second.as_mut().poll(&mut cx).is_pending());
    assert!(second_events.try_recv().is_ok());
}
