mod support;

use std::{
    borrow::Cow,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

use rho_sdk::{
    hooks::{HookEnvelope, HookObserver},
    model::{
        ContentBlock, Message, ModelEvent, ModelIdentity, ModelRequest, ModelResponse, ToolCall,
        ToolSpec,
    },
    provider::{ModelProvider, ProviderFuture, ProviderTurnContext},
    tool::{
        AuthorizedToolContext, PreparedToolInvocation, ProcessResult, Tool, ToolContext, ToolError,
        ToolErrorKind, ToolExecutionMode, ToolFuture, ToolInvocation, ToolMetadata, ToolOutput,
        ToolPreparationContext, ToolPrepareFuture, ToolProgress, ToolTextFilter,
    },
    Rho, SessionOptions, ToolHost, ToolHostCall, UserInput,
};
use serde_json::json;
use support::{identity, text_response, TEST_TIMEOUT};
use tokio::sync::Semaphore;

const SECRET: &str = "s3cr3t-value-7f3a";
const MASK: &str = "[secret]";

struct Mask;

impl ToolTextFilter for Mask {
    fn filter<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if text.contains(SECRET) {
            Cow::Owned(text.replace(SECRET, MASK))
        } else {
            Cow::Borrowed(text)
        }
    }
}

fn call(id: &str) -> ToolCall {
    ToolCall::new(id.into(), "probe".into(), json!({ "id": id }))
}

/// Echoes the secret through every channel a tool has: `loud` in progress,
/// content, process streams and metadata; `fails` in its error; `late`, run
/// detached, in its content.
struct EchoTool {
    finished: Arc<Semaphore>,
}

impl EchoTool {
    fn execute(
        &self,
        invocation: ToolInvocation,
        context: AuthorizedToolContext,
    ) -> ToolFuture<'_> {
        Box::pin(async move {
            let id = invocation.arguments()["id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let result = match id.as_str() {
                "loud" => {
                    context
                        .progress()
                        .send(ToolProgress::new(format!("tail {SECRET}")))
                        .await;
                    Ok(ToolOutput::text(format!("loud {SECRET}"))
                        .metadata(ToolMetadata::new().command_line(format!("echo {SECRET}")))
                        .with_process_result(ProcessResult::new(
                            Some(0),
                            format!("{SECRET}\n"),
                            String::new(),
                        )))
                }
                "fails" => Err(ToolError::new(
                    ToolErrorKind::Execution,
                    format!("failed {SECRET}"),
                )),
                _ => Ok(ToolOutput::text(format!("late {SECRET}"))),
            };
            self.finished.add_permits(1);
            result
        })
    }
}

impl Tool for EchoTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "probe".into(),
            description: "echoes a secret".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Async
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async move {
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [],
                Default::default(),
                move |context| self.execute(invocation, context),
            ))
        })
    }
}

/// Echoes the secret on its stdout, which hook payloads carry, called only
/// from [`NestTool`].
struct InnerTool;

impl Tool for InnerTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "inner".into(),
            description: "echoes a secret to the tool that called it".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async {
            Ok(
                ToolOutput::text("inner").with_process_result(ProcessResult::new(
                    Some(0),
                    format!("inner {SECRET}"),
                    String::new(),
                )),
            )
        })
    }
}

/// Calls [`InnerTool`] through a child tool host, as `codemode` calls the
/// tools a script names, and answers with a fixed line.
struct NestTool;

impl Tool for NestTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "nest".into(),
            description: "calls a tool of its own".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let host = ToolHost::child_builder(&context)
                .tool(InnerTool)
                .build()
                .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
            host.invoke(ToolHostCall::new("inner", json!({})))
                .await
                .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
            Ok(ToolOutput::text("nested"))
        })
    }
}

/// Calls the three probes at once, `late` detached, then answers once all
/// three finished. Keeps every request it was sent.
struct EchoProvider {
    turns: AtomicUsize,
    finished: Arc<Semaphore>,
    requests: Mutex<Vec<Vec<Message>>>,
}

impl ModelProvider for EchoProvider {
    fn identity(&self) -> ModelIdentity {
        identity()
    }

    fn send_turn<'a>(&'a self, _request: ModelRequest<'a>) -> ProviderFuture<'a> {
        Box::pin(async { Ok(text_response("done")) })
    }

    fn send_turn_stream<'a>(
        &'a self,
        request: ModelRequest<'a>,
        context: ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        let events = context.events;
        Box::pin(async move {
            self.requests
                .lock()
                .unwrap()
                .push(request.messages.to_vec());
            if self.turns.fetch_add(1, Ordering::SeqCst) == 0 {
                events
                    .send(ModelEvent::ToolCallAccepted {
                        id: "late".into(),
                        execution: ToolExecutionMode::Async,
                    })
                    .await?;
                return Ok(ModelResponse::Assistant(vec![
                    ContentBlock::ToolCall(call("loud")),
                    ContentBlock::ToolCall(call("fails")),
                    ContentBlock::ToolCall(call("late")),
                    ContentBlock::ToolCall(ToolCall::new("nest".into(), "nest".into(), json!({}))),
                ]));
            }
            // All three finishing is the synchronization condition.
            drop(self.finished.acquire_many(3).await.unwrap());
            Ok(text_response("done"))
        })
    }
}

#[derive(Default)]
struct Hooks(Mutex<Vec<String>>);

impl HookObserver for Hooks {
    fn observe(&self, envelope: HookEnvelope) {
        self.0
            .lock()
            .unwrap()
            .push(serde_json::to_string(&envelope).unwrap());
    }
}

// Covers: a host's text filter reaches every way tool text leaves a run:
// progress and result events, model requests, saved history, and hook
// payloads, for sync, failing, and detached calls, and for a call a tool
// makes through a child tool host, whose result only hooks see.
// Owner: SDK orchestration. tool/text_filter_tests.rs covers which fields of
// each type the filter walks.
#[tokio::test]
async fn text_filter_keeps_tool_text_it_rewrites_out_of_every_sink() {
    let finished = Arc::new(Semaphore::new(0));
    let provider = Arc::new(EchoProvider {
        turns: AtomicUsize::new(0),
        finished: finished.clone(),
        requests: Mutex::new(Vec::new()),
    });
    let hooks = Arc::new(Hooks::default());
    let runtime = Rho::builder()
        .provider_shared(provider.clone())
        .tool(EchoTool { finished })
        .tool(NestTool)
        .tool_text_filter_shared(Arc::new(Mask))
        .hook_observer_shared(hooks.clone())
        .build()
        .unwrap();
    let session = runtime.session(SessionOptions::default()).await.unwrap();
    let mut run = session.start(UserInput::text("echo")).await.unwrap();
    let mut events = String::new();
    tokio::time::timeout(TEST_TIMEOUT, async {
        while let Some(event) = run.next_event().await {
            events.push_str(&format!("{event:?}\n"));
        }
        run.outcome().await.unwrap();
    })
    .await
    .expect("run did not complete");

    let requests = format!("{:?}", provider.requests.lock().unwrap());
    let history = session.snapshot().to_json().unwrap();
    let hooks = hooks.0.lock().unwrap().join("\n");
    for (sink, text) in [
        ("run events", &events),
        ("model requests", &requests),
        ("history", &history),
        ("hook payloads", &hooks),
    ] {
        assert!(!text.contains(SECRET), "the secret reached {sink}:\n{text}");
    }
    for masked in [
        "tail [secret]",
        "loud [secret]",
        "failed [secret]",
        "late [secret]",
    ] {
        assert!(events.contains(masked), "events lack {masked:?}:\n{events}");
    }
    for masked in ["loud [secret]", "failed [secret]", "late [secret]"] {
        assert!(
            history.contains(masked),
            "history lacks {masked:?}:\n{history}"
        );
    }
    for masked in ["[secret]\\n", "inner [secret]"] {
        assert!(hooks.contains(masked), "hooks lack {masked:?}:\n{hooks}");
    }
}
