use std::{
    num::NonZeroUsize,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, ContentBlock, Seq, SessionEvent as WireEvent, SessionPromptParams,
    SessionSteerParams, SessionSteerQuery, ToolCallUpdate,
};
use rho_sdk::{
    model::{
        self, Message, ModelEvent, ModelIdentity, ModelRequest, ModelResponse, ToolCall, ToolSpec,
    },
    provider::{ModelProvider, ProviderFuture, ProviderTurnContext},
    tool::{Tool, ToolContext, ToolFuture, ToolInvocation, ToolOutput},
    CompactionFuture, CompactionOutput, CompactionPolicy, CompactionRequest, CompactionTrigger,
    Compactor, ProviderError, ProviderErrorKind, Retryability,
};
use tempfile::TempDir;
use tokio::{sync::Semaphore, time::timeout};

use super::TurnSteps;
use crate::app::{
    daemon_host::{
        jobs::{JobRegistry, JobStore},
        sessions::{
            feed::message_text,
            test_sessions::{load_running, until, TEST_BUDGET},
            LoadedSession, Sessions,
        },
        wire::session_to_wire,
    },
    pull_requests::ScriptedForge,
    session_runtime::TurnKeys,
};
use crate::{
    session::tree::{DisplayRowOrigin, NodeId, ProjectedMessage},
    tools::sdk_registry::AppToolSet,
};

/// How many model requests a test turn sends.
const STEPS: usize = 7;

/// Streams `step <n>`, waits to be let on, then answers with that and a call
/// of [`Echo`], and with that alone in the last step. Its calls share one
/// id, as some providers' do.
struct Stepped {
    asked: AtomicUsize,
    /// The step whose request is refused once as too large, `0` for none.
    overflows: AtomicUsize,
    answers: Semaphore,
}

impl ModelProvider for Stepped {
    fn identity(&self) -> ModelIdentity {
        ModelIdentity::new("test", "test", "model")
    }

    fn send_turn<'a>(&'a self, _request: ModelRequest<'a>) -> ProviderFuture<'a> {
        Box::pin(async { Err(ProviderError::interrupted("streams only")) })
    }

    fn send_turn_stream<'a>(
        &'a self,
        request: ModelRequest<'a>,
        context: ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            let step = self.asked.load(Ordering::Relaxed) + 1;
            if self.overflows.load(Ordering::Relaxed) == step {
                self.overflows.store(0, Ordering::Relaxed);
                return Err(ProviderError::new(
                    ProviderErrorKind::ContextOverflow,
                    "too large",
                    Retryability::Permanent,
                ));
            }
            self.asked.store(step, Ordering::Relaxed);
            let text = format!("step {step}");
            let events = context.events;
            events.send(ModelEvent::OutputDelta(text.clone())).await?;
            tokio::select! {
                answer = self.answers.acquire() => answer.expect("never closed").forget(),
                () = request.cancellation.cancelled() => {
                    return Err(ProviderError::interrupted("cancelled"));
                }
            }
            let call = ToolCall::new("call".into(), "echo".into(), serde_json::json!({}));
            let call = (step < STEPS).then_some(model::ContentBlock::ToolCall(call));
            let text = model::ContentBlock::Text(text);
            Ok(ModelResponse::Assistant(
                [text].into_iter().chain(call).collect(),
            ))
        })
    }
}

struct Echo;

impl Tool for Echo {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "echo".into(),
            description: "test tool".into(),
            input_schema: serde_json::json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async { Ok(ToolOutput::text("echoed")) })
    }
}

/// Keeps the last reply and what follows it.
struct KeepsLastStep;

impl Compactor for KeepsLastStep {
    fn compact<'a>(&'a self, request: CompactionRequest) -> CompactionFuture<'a> {
        Box::pin(async move {
            let messages = request.messages();
            let summary = Message::compaction_summary(CompactionTrigger::Automatic, "summary");
            let last = messages
                .iter()
                .rposition(|message| message.completed_assistant_content().is_some())
                .unwrap();
            let kept = messages[last..].iter().cloned();
            CompactionOutput::new([summary].into_iter().chain(kept).collect())
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Compacted {
    Yes,
    NotYet,
}

/// What a client shows of a turn: each message and call once, as its last
/// event left it.
#[derive(Clone, Debug, PartialEq)]
enum Shown {
    Text(wire::MessageId, String),
    Call(Box<ToolCallUpdate>),
    /// Its saved id is its own, and its saved row counts the messages of the
    /// save before it.
    Compaction(Compacted),
}

fn show(events: impl IntoIterator<Item = WireEvent>) -> Vec<Shown> {
    let mut all: Vec<Shown> = Vec::new();
    for event in events {
        match event {
            WireEvent::UserMessage {
                message, content, ..
            } => {
                let text = message_text(&content);
                all.push(Shown::Text(message, text));
            }
            WireEvent::AgentMessageChunk { message, text } => {
                let open = all.iter_mut().find_map(|shown| match shown {
                    Shown::Text(id, open) if *id == message => Some(open),
                    _ => None,
                });
                match open {
                    Some(open) => open.push_str(&text),
                    None => all.push(Shown::Text(message, text)),
                }
            }
            WireEvent::ToolCall(update) => {
                let open = all.iter_mut().find_map(|shown| match shown {
                    Shown::Call(open) if open.id == update.id => Some(open),
                    _ => None,
                });
                let Some(open) = open else {
                    all.push(Shown::Call(update));
                    continue;
                };
                let update = *update;
                open.title = update.title.or(open.title.take());
                open.kind = update.kind.or(open.kind.take());
                open.status = update.status.or(open.status.take());
                open.raw_input = update.raw_input.or(open.raw_input.take());
                open.content = update.content.or(open.content.take());
                open.locations = update.locations.or(open.locations.take());
                open.display = update.display.or(open.display.take());
            }
            WireEvent::Compaction { status, .. } => {
                let status = match status {
                    wire::CompactionStatus::Completed { .. } => Compacted::Yes,
                    _ => Compacted::NotYet,
                };
                match all.last_mut() {
                    Some(Shown::Compaction(open)) => *open = status,
                    _ => all.push(Shown::Compaction(status)),
                }
            }
            _ => {}
        }
    }
    all
}

/// How a test turn ends.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ends {
    Answered,
    /// Cancelled while its last step streams.
    Cancelled,
}

/// When a test turn's context is compacted.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Compacts {
    Never,
    /// Before requests of many messages.
    Ahead,
    /// Once this step's request was refused as too large.
    Refused(usize),
}

fn steered(session: &LoadedSession) -> SessionSteerQuery {
    SessionSteerQuery::new(
        SessionSteerParams {
            session: session_to_wire(session.id.clone()),
            text: "steer".into(),
        },
        Vec::new(),
    )
}

// Covers: at every step of a turn, a client that attaches is shown what one
// that followed it was, message ids included, though all but the last two
// steps come from the saved transcript, and so it stays once the turn ends:
// with a steer applied mid-turn, call ids the provider reuses, compactions
// before a request and after a refused one, and a cancel mid-stream. Losing
// or repeating a step here shows a client a wrong conversation until it
// reloads; replaying more makes a long turn slow to open.
// Owner: daemon session turn
#[tokio::test]
async fn a_reset_mid_turn_shows_what_the_live_events_did() {
    for (ends, compacts) in [
        (Ends::Answered, Compacts::Never),
        (Ends::Cancelled, Compacts::Never),
        (Ends::Answered, Compacts::Ahead),
        (Ends::Answered, Compacts::Refused(4)),
    ] {
        let name = format!("{ends:?}, compacts {compacts:?}");
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let provider = Arc::new(Stepped {
            asked: AtomicUsize::new(0),
            overflows: AtomicUsize::new(match compacts {
                Compacts::Refused(step) => step,
                Compacts::Never | Compacts::Ahead => 0,
            }),
            answers: Semaphore::new(0),
        });
        let mut sdk = rho_sdk::Rho::builder()
            .provider_shared(Arc::clone(&provider) as _)
            .tool(Echo);
        let messages = match compacts {
            Compacts::Never => None,
            Compacts::Ahead => NonZeroUsize::new(6),
            Compacts::Refused(_) => Some(NonZeroUsize::MAX),
        };
        if let Some(messages) = messages {
            sdk = sdk
                .compactor(KeepsLastStep)
                .compaction_policy(CompactionPolicy::after_messages(messages));
        }
        let sdk = sdk.build().unwrap();
        let session = load_running(&sessions, &root, Arc::clone(&provider) as _, sdk).await;
        let prompt = sessions.prompt(SessionPromptParams {
            author: wire::PromptAuthor::Person,
            session: session_to_wire(session.id.clone()),
            content: vec![ContentBlock::Text {
                text: "prompt".into(),
            }],
            timeout_ms: None,
            environment: std::iter::empty::<(String, String)>().collect(),
            idempotency_key: None,
            grant: None,
        });
        timeout(TEST_BUDGET, prompt).await.unwrap().unwrap();

        let live = || session.feed.buffered_for_tests();
        let shown = |events: Vec<WireEvent>| {
            let mut shown = show(events);
            // The reply after a refused request saves together with the
            // compaction before it, whose row a node keeps last.
            if matches!(compacts, Compacts::Refused(_)) {
                shown.retain(|shown| !matches!(shown, Shown::Compaction(_)));
            }
            shown
        };
        for step in 1..=STEPS {
            let text = format!("step {step}");
            let streams = |event: &WireEvent| matches!(event, WireEvent::AgentMessageChunk { text: chunk, .. } if *chunk == text);
            until(|| live().iter().any(streams), &text).await;
            let replay = session.feed.reset_replay_for_tests();
            let requests = replay
                .iter()
                .filter(|event| **event == WireEvent::ProviderRequest);
            assert_eq!(requests.count(), step.min(2), "{name}, step {step}");
            assert_eq!(shown(replay), shown(live()), "{name}, step {step}");
            if step == 2 {
                sessions.steer(steered(&session)).await.unwrap();
            }
            if step < STEPS || ends == Ends::Answered {
                provider.answers.add_permits(1);
            }
        }
        if ends == Ends::Cancelled {
            session.cancel_turn();
        }
        let idle = || {
            let job = sessions.jobs.get(&session.job);
            job.is_some_and(|job| !job.state.in_progress())
        };
        until(idle, "the turn ends").await;
        let replay = session.feed.reset_replay_for_tests();
        assert_eq!(shown(replay), shown(live()), "{name}, ended");
    }
}

// Covers: saved rows move only up to a request whose reply is saved, and not
// while one of them calls a tool whose result is saved after that reply: the
// call would show clients as interrupted though it finished. Nor do they move
// past earlier rows no client is replayed yet, which would then be lost.
// Owner: daemon session turn
#[test]
fn rows_move_up_to_a_request_with_all_its_results() {
    let keys = TurnKeys::for_tests("turn");
    let row = |message, key| ProjectedMessage {
        message_origin: None,
        output: None,
        origin: None,
        message,
        saved_at: None,
        key,
        turn_end: None,
        in_turn: true,
        subagent: None,
        settled: None,
    };
    let reply = |number: u32, call: &str| {
        let call = ToolCall::new(call.into(), "echo".into(), serde_json::json!({}));
        let reply = vec![model::ContentBlock::ToolCall(call)];
        row(Message::Assistant(reply.into()), Some(keys.reply(number)))
    };
    let result = |call: &str| {
        let result = model::ToolResult::succeeded(call, "done");
        row(Message::ToolResult(result.into()), None)
    };
    let earlier = DisplayRowOrigin {
        node: NodeId::new(),
        row: 0,
    };
    for (name, after, rows, moved) in [
        (
            "no later reply",
            None,
            vec![reply(1, "a"), result("a")],
            None,
        ),
        (
            "a result before the reply",
            None,
            vec![reply(1, "a"), result("a"), reply(2, "b")],
            Some(2),
        ),
        (
            "a result after the reply",
            None,
            vec![reply(1, "a"), reply(2, "b"), result("a")],
            None,
        ),
        (
            "after rows not replayed",
            Some(&earlier),
            vec![reply(1, "a"), result("a"), reply(2, "b")],
            None,
        ),
    ] {
        let mut steps = TurnSteps::new(AppToolSet::disabled());
        steps.request = Some((keys.reply(2), Seq(1)));
        let steps = steps.saved(None, after, &rows).map(|(rows, _)| rows.len());
        assert_eq!(steps, moved, "{name}");
    }
}
