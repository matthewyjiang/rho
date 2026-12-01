use std::collections::HashMap;

use pretty_assertions::assert_eq;
use rho_protocol::{
    display::{
        NotificationDelivery, Presentation, ToolCard, ToolCardStatus, ToolFamily, ToolHeader,
    },
    ContentBlock, MessageId, ModelRef, PermissionMode as WireMode, SessionEvent as WireEvent,
    ToolCallId, ToolCallUpdate, ToolStatus,
};
use rho_sdk::model::ContextUsage;
use tokio::sync::mpsc;

use super::ExternalRunFeed;
use crate::{
    agent::AgentRuntime,
    app::subagent_pool::ChildEvent,
    cli_runtime::status_sink::RunObserver,
    permission::PermissionMode,
    presentation::parent_message_card,
    run_artifacts::{AttachmentEvent, RunArtifactIdentity},
};

/// What the feed of a run of `worker` on Antigravity, pinned to `model`
/// and in `mode`, sends when the run records `recorded`, in order.
fn sent(
    model: Option<&str>,
    mode: PermissionMode,
    recorded: Vec<AttachmentEvent>,
) -> Vec<ChildEvent> {
    let identity = RunArtifactIdentity {
        agent_id: "worker".into(),
        agent_fingerprint: "fingerprint".into(),
        provider: "antigravity".into(),
        model: model.map(str::to_owned),
        runtime: AgentRuntime::Antigravity,
        reasoning: None,
    };
    let (events, mut sent) = mpsc::unbounded_channel();
    let mut feed = ExternalRunFeed::new(events, &identity, mode);
    for event in &recorded {
        feed.recorded(event);
    }
    std::iter::from_fn(|| sent.try_recv().ok()).collect()
}

/// `events`' session events, with each message id named by the order it
/// first appears in, as `m0`, `m1`, ...
fn session_events(events: Vec<ChildEvent>) -> Vec<WireEvent> {
    let mut names: HashMap<MessageId, MessageId> = HashMap::new();
    let mut name = |id: &mut MessageId| {
        let count = names.len();
        *id = names
            .entry(id.clone())
            .or_insert_with(|| MessageId::new(format!("m{count}")))
            .clone();
    };
    events
        .into_iter()
        .filter_map(|event| match event {
            ChildEvent::Session(event) => Some(event),
            ChildEvent::Opened { .. } => None,
        })
        .map(|mut event| {
            match &mut event {
                WireEvent::UserMessage { message, .. }
                | WireEvent::AgentMessageChunk { message, .. }
                | WireEvent::ThoughtChunk { message, .. } => name(message),
                _ => {}
            }
            event
        })
        .collect()
}

fn card(status: ToolCardStatus) -> ToolCard {
    ToolCard::new(
        status,
        ToolFamily::FileCommand,
        ToolHeader::shell("$", Some("cargo test".into())),
    )
}

fn call(id: &str, status: ToolStatus, title: Option<&str>, display: Presentation) -> WireEvent {
    WireEvent::tool_call(ToolCallUpdate {
        id: ToolCallId::new(id),
        title: title.map(str::to_owned),
        kind: None,
        status: Some(status),
        raw_input: None,
        content: None,
        locations: None,
        display: Some(display),
    })
}

// Covers: an external run's recorded events show as its session's: the
// prompt as a user message, its text and reasoning as messages split at
// tool calls, its calls by their keys with the cards Rho draws, and its
// context use; what only its status tells shows nothing.
#[test]
fn an_external_runs_record_shows_as_its_sessions_events() {
    let finished = Presentation::Card(card(ToolCardStatus::Ok));
    let text = |text: &str| AttachmentEvent::AssistantTextDelta(text.into());
    let recorded = vec![
        AttachmentEvent::Prompt("Run the tests.".into()),
        AttachmentEvent::StepStarted,
        AttachmentEvent::ReasoningDelta("Plan.".into()),
        text("Running "),
        text("them."),
        AttachmentEvent::ToolStarted {
            key: Some("run-1".into()),
            card: card(ToolCardStatus::Running),
        },
        AttachmentEvent::ToolFinished {
            key: Some("run-1".into()),
            presentation: finished.clone(),
        },
        text("All pass."),
        AttachmentEvent::ContextUsage(ContextUsage::provider_reported(1200, Some(200_000))),
        AttachmentEvent::Completed,
    ];

    let shown = session_events(sent(None, PermissionMode::Bypass, recorded));

    let message = |id: &str| MessageId::new(id);
    let chunk = |id: &str, text: &str| WireEvent::AgentMessageChunk {
        message: message(id),
        text: text.into(),
    };
    assert_eq!(
        shown,
        vec![
            WireEvent::UserMessage {
                message: message("m0"),
                content: vec![ContentBlock::Text {
                    text: "Run the tests.".into()
                }],
                steer: None,
            },
            WireEvent::ThoughtChunk {
                message: message("m1"),
                text: "Plan.".into()
            },
            chunk("m2", "Running "),
            chunk("m2", "them."),
            call(
                "run-1",
                ToolStatus::InProgress,
                Some("cargo test"),
                Presentation::Card(card(ToolCardStatus::Running)),
            ),
            call("run-1", ToolStatus::Completed, None, finished),
            chunk("m3", "All pass."),
            WireEvent::Usage {
                used_tokens: 1200,
                window_tokens: Some(200_000),
                cost_usd_micros: None,
            },
        ]
    );
}

// Covers: the session opens once, before its first event, as the agent
// with the model and mode it was bound with; an agent that pins no model
// shows its runtime's default.
#[test]
fn an_external_runs_session_opens_once_with_its_binding() {
    let opened = |model: Option<&str>| {
        let sent = sent(
            model,
            PermissionMode::AllowEdits,
            vec![
                AttachmentEvent::Prompt("Go.".into()),
                AttachmentEvent::Notice("acp: note".into()),
            ],
        );
        let first = matches!(sent.first(), Some(ChildEvent::Opened { .. }));
        let opened = sent
            .into_iter()
            .filter_map(|event| match event {
                ChildEvent::Opened { options, agent } => Some((
                    agent,
                    options.model.current,
                    options.permission_mode.current,
                )),
                ChildEvent::Session(_) => None,
            })
            .collect::<Vec<_>>();
        (first, opened)
    };
    let model = |model: &str| ModelRef {
        provider: "antigravity".into(),
        model: model.into(),
    };

    assert_eq!(
        [opened(Some("gemini-3.8-flash")), opened(None)],
        [
            (
                true,
                vec![(
                    "worker".to_owned(),
                    model("gemini-3.8-flash"),
                    WireMode::AllowEdits
                )]
            ),
            (
                true,
                vec![("worker".to_owned(), model("default"), WireMode::AllowEdits)]
            ),
        ]
    );
}

// Covers: a parent's message the run received shows as the notification
// card Rho draws for it, and the run's text after it starts a new message.
#[test]
fn a_parent_message_shows_as_its_card() {
    let message = parent_message_card(
        "Also lint.".into(),
        NotificationDelivery::Received,
        "steered into the running turn".into(),
    );
    let shown = session_events(sent(
        None,
        PermissionMode::Bypass,
        vec![
            AttachmentEvent::AssistantTextDelta("Testing.".into()),
            AttachmentEvent::Message(Box::new(message.clone())),
            AttachmentEvent::AssistantTextDelta("Linting.".into()),
        ],
    ));

    let shapes = shown
        .iter()
        .map(|event| match event {
            WireEvent::AgentMessageChunk { message, .. } => format!("text {}", message.as_str()),
            WireEvent::Card { display, .. } => {
                format!(
                    "card shows the message: {}",
                    display.as_deref() == Some(&message)
                )
            }
            other => format!("{other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        shapes,
        ["text m0", "card shows the message: true", "text m1"]
    );
}
