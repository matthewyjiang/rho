//! The session a run on an external agent runtime (Claude Code,
//! Antigravity) shows its followers: the wire events of what the run
//! records ([`AttachmentEvent`]), sent to the daemon that follows the run as
//! a Rho child's are ([`ChildEvent`]), so clients observe it the same way.
//!
//! The run keeps its runtime's own conversation; Rho saves no session file
//! of it, so what clients see of it is what its follower kept of these
//! events. How the run ended comes from its status, as a Rho child's does.

use rho_protocol::{
    display::{Presentation, ToolCard, ToolCardStatus, ToolHeader},
    ContentBlock, ModelChoice, ModelOptions, ModelRef, PermissionModeOptions,
    SessionEvent as WireEvent, SessionOptions, ToolCallId, ToolCallUpdate, ToolStatus,
};

use super::{
    message_ids::{fresh_message_id, ChunkKind, MessageStream},
    status_update,
};
use crate::{
    app::subagent_pool::{ChildEvent, ChildEventSender},
    cli_runtime::status_sink::RunObserver,
    display_transcript::{DisplayRow, NotificationRow},
    permission::PermissionMode,
    run_artifacts::{AttachmentEvent, RunArtifactIdentity},
};

/// The model an external run shows when its agent pins none: the runtime
/// chooses, and reports which only as the run goes.
const RUNTIME_DEFAULT_MODEL: &str = "default";

/// Streams one external run's session to its follower. Opens the session
/// with the run's first recorded event, its prompt, once the run has
/// capacity and starts.
pub(crate) struct ExternalRunFeed {
    events: ChildEventSender,
    /// The session's options and agent, until the session opens.
    unopened: Option<(SessionOptions, String)>,
    messages: MessageStream,
}

impl ExternalRunFeed {
    /// The feed of a run of agent `agent`, bound as `identity`, in
    /// permission mode `mode`, sending to `events`.
    pub(crate) fn new(
        events: ChildEventSender,
        identity: &RunArtifactIdentity,
        mode: PermissionMode,
    ) -> Self {
        Self {
            events,
            unopened: Some((options(identity, mode), identity.agent_id.clone())),
            messages: MessageStream::default(),
        }
    }

    fn send(&self, event: ChildEvent) {
        // The follower went away: nobody watches the run any more.
        let _ = self.events.send(event);
    }

    /// The wire events of `event`; none for what clients are told another
    /// way, or not at all.
    fn wire_events(&mut self, event: &AttachmentEvent) -> Vec<WireEvent> {
        match event {
            AttachmentEvent::Prompt(text) => vec![WireEvent::UserMessage {
                message: fresh_message_id(),
                content: vec![ContentBlock::Text { text: text.clone() }],
                steer: None,
            }],
            AttachmentEvent::Message(card) => {
                let row = DisplayRow::Notification(Box::new(NotificationRow {
                    card: (**card).clone(),
                    info: None,
                }));
                vec![super::card(&row).event]
            }
            AttachmentEvent::AssistantTextDelta(text) => vec![WireEvent::AgentMessageChunk {
                message: self.messages.chunk(ChunkKind::Agent),
                text: text.clone(),
            }],
            AttachmentEvent::ReasoningDelta(text) => vec![WireEvent::ThoughtChunk {
                message: self.messages.chunk(ChunkKind::Thought),
                text: text.clone(),
            }],
            AttachmentEvent::ToolStarted { key, card } => {
                vec![WireEvent::tool_call(ToolCallUpdate {
                    title: card_title(card),
                    ..card_update(key.as_deref(), card)
                })]
            }
            AttachmentEvent::ToolUpdated { key, card } => {
                vec![WireEvent::tool_call(card_update(key.as_deref(), card))]
            }
            AttachmentEvent::ToolFinished { key, presentation } => {
                let status = match presentation {
                    Presentation::Card(card) | Presentation::SummaryCard(card) => {
                        tool_status(card.status)
                    }
                    Presentation::Notification(_) => Some(ToolStatus::Completed),
                };
                vec![WireEvent::tool_call(ToolCallUpdate {
                    display: Some(presentation.clone()),
                    ..status_update(call_id(key.as_deref()), status)
                })]
            }
            AttachmentEvent::Notice(text) => vec![WireEvent::Notice { text: text.clone() }],
            AttachmentEvent::ContextUsage(usage) => usage
                .tokens
                .map(|used_tokens| WireEvent::Usage {
                    used_tokens,
                    window_tokens: usage.context_window,
                    cost_usd_micros: None,
                })
                .into_iter()
                .collect(),
            // Argument previews are a Rho child's alone; a model call's
            // usage and a step's start show in the run's status; the run's
            // end comes from its status, which the follower reports.
            AttachmentEvent::ToolPreview { .. }
            | AttachmentEvent::Usage(_)
            | AttachmentEvent::ModelCallCompleted { .. }
            | AttachmentEvent::StepStarted
            | AttachmentEvent::ProviderStreamReset
            | AttachmentEvent::Completed
            | AttachmentEvent::Cancelled
            | AttachmentEvent::Failed(_) => Vec::new(),
        }
    }
}

impl RunObserver for ExternalRunFeed {
    fn recorded(&mut self, event: &AttachmentEvent) {
        if let Some((options, agent)) = self.unopened.take() {
            self.send(ChildEvent::Opened {
                options: Box::new(options),
                agent,
            });
        }
        let events = self.wire_events(event);
        if events.iter().any(|event| {
            !matches!(
                event,
                WireEvent::AgentMessageChunk { .. } | WireEvent::ThoughtChunk { .. }
            )
        }) {
            // Text after anything else starts a message.
            self.messages.interrupt();
        }
        for event in events {
            self.send(ChildEvent::Session(event));
        }
    }
}

/// The options an external run's session shows: the model and mode it was
/// bound with, which nobody changes while it runs.
fn options(identity: &RunArtifactIdentity, mode: PermissionMode) -> SessionOptions {
    let model = identity
        .model
        .clone()
        .unwrap_or_else(|| RUNTIME_DEFAULT_MODEL.to_owned());
    let current = ModelRef {
        provider: identity.provider.clone(),
        model: model.clone(),
    };
    SessionOptions {
        model: ModelOptions {
            available: vec![ModelChoice {
                model: current.clone(),
                label: model,
            }],
            current,
            // The runtime signs in itself; its sign-in is its provider's.
            auth: identity.provider.clone(),
        },
        reasoning: None,
        fast_mode: None,
        permission_mode: PermissionModeOptions {
            current: mode.into(),
            available: vec![mode.into()],
        },
        commands: Vec::new(),
        added_dirs: Vec::new(),
    }
}

/// The update that shows `card` as call `key`'s, with the status it draws.
fn card_update(key: Option<&str>, card: &ToolCard) -> ToolCallUpdate {
    ToolCallUpdate {
        display: Some(Presentation::Card(card.clone())),
        ..status_update(call_id(key), tool_status(card.status))
    }
}

/// The title of the call `card` shows, as its header names it without
/// the status marker: a shell call's bare command, as a Rho child's.
fn card_title(card: &ToolCard) -> Option<String> {
    match &card.header {
        ToolHeader::Call {
            verb,
            primary: Some(primary),
        } if !primary.is_empty() => Some(format!("{verb}({primary})")),
        ToolHeader::Call { verb, .. } => Some(verb.clone()),
        ToolHeader::Shell {
            command: Some(command),
            ..
        } if !command.is_empty() => Some(command.clone()),
        ToolHeader::Shell { prompt, .. } => Some(prompt.clone()),
        ToolHeader::StatusFirst { identity, .. } => Some(identity.clone()),
        // `Unknown`, or a header a newer protocol adds.
        _ => None,
    }
}

/// Call `key`'s id; a fresh one for a call recorded without a key, which no
/// later event names.
fn call_id(key: Option<&str>) -> ToolCallId {
    ToolCallId::new(key.map_or_else(
        || format!("call-{}", uuid::Uuid::new_v4()),
        ToOwned::to_owned,
    ))
}

fn tool_status(status: ToolCardStatus) -> Option<ToolStatus> {
    match status {
        ToolCardStatus::Running => Some(ToolStatus::InProgress),
        ToolCardStatus::Ok => Some(ToolStatus::Completed),
        ToolCardStatus::Error => Some(ToolStatus::Failed),
        ToolCardStatus::Interrupted => Some(ToolStatus::Cancelled),
        // `Unknown`, or a status a newer protocol adds.
        _ => None,
    }
}

#[cfg(test)]
#[path = "external_tests.rs"]
mod tests;
