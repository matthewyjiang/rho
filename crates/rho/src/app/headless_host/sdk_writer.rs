//! Rho runtime attachment recording: SDK events to journal lines.
//!
//! Keeps [`crate::run_artifacts::AttachmentWriter`] free of SDK types.
//!
//! Production Rho runs translate events with [`translate_run_event`] and feed
//! [`crate::run_artifacts::RunArtifactSink`]. [`SdkAttachmentWriter`] is a
//! test-only convenience that owns a journal writer for unit coverage.

use super::event_adapter::{SdkEventAdapter, ViewEvent};
use crate::{presentation::view_model_event::ViewModelEvent, run_artifacts::AttachmentEvent};
use rho_protocol::display::ToolFact;

/// Test-only helper that records Rho SDK run events into a journal writer.
///
/// Production uses [`translate_run_event`] with [`crate::run_artifacts::RunArtifactSink`].
#[cfg(test)]
pub(super) struct SdkAttachmentWriter {
    writer: crate::run_artifacts::AttachmentWriter,
    adapter: SdkEventAdapter,
}

#[cfg(test)]
impl SdkAttachmentWriter {
    pub(super) fn new(
        result_path: &std::path::Path,
        cwd: std::path::PathBuf,
        prompt: &str,
    ) -> anyhow::Result<Self> {
        let mut writer = crate::run_artifacts::AttachmentWriter::open(
            result_path,
            crate::run_artifacts::JournalStart::New,
        )?;
        writer.write_event(&AttachmentEvent::Prompt(prompt.to_string()))?;
        Ok(Self {
            writer,
            adapter: SdkEventAdapter::new(cwd, Default::default()),
        })
    }

    pub(super) fn on_event(&mut self, event: &rho_sdk::RunEvent) -> anyhow::Result<()> {
        for attachment in translate_run_event(&mut self.adapter, event) {
            self.writer.write_event(&attachment)?;
        }
        Ok(())
    }
}

/// Translate one SDK event into zero or more attachment events.
pub(super) fn translate_run_event(
    adapter: &mut SdkEventAdapter,
    event: &rho_sdk::RunEvent,
) -> Vec<AttachmentEvent> {
    adapter
        .translate(event.clone())
        .into_iter()
        .filter_map(|view_event| match view_event {
            ViewEvent::Update(update) => attachment_update(adapter, update),
            ViewEvent::Notice(notice) => Some(AttachmentEvent::Notice(notice)),
            // Asked by no call; a call's card says it waits instead
            // ([`translate_running_call`]).
            ViewEvent::Questionnaire { request } => Some(AttachmentEvent::Notice(format!(
                "asks in the parent: {}",
                request.title()
            ))),
            ViewEvent::Completed => {
                adapter.clear_attachment_preview_keys();
                Some(AttachmentEvent::Completed)
            }
            ViewEvent::Cancelled => {
                adapter.clear_attachment_preview_keys();
                Some(AttachmentEvent::Cancelled)
            }
            ViewEvent::Failed(message) => {
                adapter.clear_attachment_preview_keys();
                Some(AttachmentEvent::Failed(message))
            }
        })
        .collect()
}

/// Whether a running call waits for an answer to a question it asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CallWaits {
    ForAnswer,
    No,
}

/// The card of the running call `call_id` at its last `progress`, saying so
/// while it `waits` for an answer.
pub(super) fn translate_running_call(
    adapter: &mut SdkEventAdapter,
    call_id: rho_sdk::ToolCallId,
    progress: rho_sdk::tool::ToolProgress,
    waits: CallWaits,
) -> Vec<AttachmentEvent> {
    let event = rho_sdk::RunEvent::ToolUpdated { call_id, progress };
    let mut attachments = translate_run_event(adapter, &event);
    if waits == CallWaits::ForAnswer {
        for attachment in &mut attachments {
            if let AttachmentEvent::ToolUpdated { card, .. } = attachment {
                // First, where a collapsed card still shows it.
                let text = "waiting for an answer in the parent".into();
                card.facts.insert(0, ToolFact::Text { text });
            }
        }
    }
    attachments
}

fn attachment_update(
    adapter: &mut SdkEventAdapter,
    update: ViewModelEvent,
) -> Option<AttachmentEvent> {
    match update {
        ViewModelEvent::OutputDelta(text) => Some(AttachmentEvent::AssistantTextDelta(text)),
        ViewModelEvent::ReasoningDelta(text) => Some(AttachmentEvent::ReasoningDelta(text)),
        ViewModelEvent::ToolStarted { call_id, card }
        | ViewModelEvent::ToolCallProposed { call_id, card } => {
            let key = adapter.attachment_key_for_call(&call_id);
            Some(AttachmentEvent::ToolStarted {
                key: Some(key),
                card,
            })
        }
        ViewModelEvent::ToolCallUpdated {
            index,
            call_id,
            card,
        } => {
            let key = adapter.attachment_key_for_preview(index, call_id.as_ref());
            card.map(|card| AttachmentEvent::ToolPreview { key, card })
        }
        ViewModelEvent::ToolUpdated { call_id, card } => {
            let key = adapter.attachment_key_for_call(&call_id);
            Some(AttachmentEvent::ToolUpdated {
                key: Some(key),
                card,
            })
        }
        ViewModelEvent::ToolFinished {
            call_id,
            presentation,
            ..
        } => {
            let key = adapter.take_attachment_key_for_call(&call_id);
            Some(AttachmentEvent::ToolFinished {
                key: Some(key),
                presentation,
            })
        }
        ViewModelEvent::ToolDetached { .. } => None,
        ViewModelEvent::RunStarted => None,
        ViewModelEvent::StepStarted(_) => Some(AttachmentEvent::StepStarted),
        // The delegated reporter correlates parent bodies with SteeringApplied
        // before projecting SDK events. This adapter has no message receipts.
        ViewModelEvent::SteeringApplied(_) | ViewModelEvent::SteeringDelivered(_) => None,
        ViewModelEvent::ProviderStreamReset(_) => {
            adapter.clear_attachment_preview_keys();
            Some(AttachmentEvent::ProviderStreamReset)
        }
        ViewModelEvent::ProviderRetry => None,
        ViewModelEvent::LiveOutputText(_) => None,
        ViewModelEvent::ContextUsage(usage) => Some(AttachmentEvent::ContextUsage(usage)),
        ViewModelEvent::Usage(usage) => Some(AttachmentEvent::Usage(usage)),
        ViewModelEvent::ModelCallCompleted { metrics, .. } => {
            let generation_output_tokens = metrics.resolved_generation_tokens()?;
            let generation_time = metrics.generation_time?;
            Some(AttachmentEvent::ModelCallCompleted {
                generation_output_tokens,
                generation_time_ms: u64::try_from(generation_time.as_millis()).unwrap_or(u64::MAX),
            })
        }
    }
}

#[cfg(test)]
#[path = "sdk_writer_tests.rs"]
mod tests;
