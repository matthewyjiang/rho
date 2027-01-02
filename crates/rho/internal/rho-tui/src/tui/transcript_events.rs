//! Apply provider events to the conversation and host activity state.

use std::time::Instant;

use ratatui::{backend::Backend, Terminal};

use crate::tui::DefaultTerminal;
use rho_sessions::presentation::view_model_event::ViewModelEvent;

use super::{
    activity::{ActivityPhase, ProviderRetryHint},
    daemon_failure::failed,
    App, Entry, StreamKind, ToolEntry,
};

fn should_finish_streams_before_recording(event: &ViewModelEvent) -> bool {
    match event {
        ViewModelEvent::StepStarted(_)
        | ViewModelEvent::ToolCallUpdated { .. }
        | ViewModelEvent::ToolCallProposed { .. }
        | ViewModelEvent::ToolStarted { .. }
        | ViewModelEvent::ToolFinished { .. }
        | ViewModelEvent::ToolDetached { .. } => true,
        ViewModelEvent::RunStarted
        | ViewModelEvent::ProviderStreamReset(_)
        | ViewModelEvent::ProviderRetry
        | ViewModelEvent::OutputDelta(_)
        | ViewModelEvent::ReasoningDelta(_)
        | ViewModelEvent::LiveOutputText(_)
        | ViewModelEvent::ContextUsage(_)
        | ViewModelEvent::Usage(_)
        | ViewModelEvent::ModelCallCompleted(_)
        | ViewModelEvent::ToolUpdated { .. } => false,
    }
}

impl App {
    pub(super) fn handle_agent_event<B: Backend>(
        &mut self,
        event: ViewModelEvent,
        terminal: &mut Terminal<B>,
    ) -> Result<bool, B::Error> {
        if let Some(phase) = ActivityPhase::after(&event) {
            self.turn.set_activity_phase(phase);
        }
        match event {
            ViewModelEvent::OutputDelta(text) => {
                self.usage.live_stream.add_output_text(&text);
                let switched = self.chat.switch_stream_kind(StreamKind::Assistant);
                let drained = self.receive_stream_delta(terminal, StreamKind::Assistant, &text)?;
                Ok(switched || drained)
            }
            ViewModelEvent::ReasoningDelta(text) => {
                self.usage.live_stream.add_output_text(&text);
                self.chat.reasoning.on_reasoning_delta();
                // Retain hidden reasoning too; visibility is applied when rendering.
                let switched = self.chat.switch_stream_kind(StreamKind::Reasoning);
                let drained = self.receive_stream_delta(terminal, StreamKind::Reasoning, &text)?;
                Ok(switched || drained)
            }
            other => {
                if should_finish_streams_before_recording(&other) {
                    self.chat.finish_streams();
                }
                if let Some(entry) = self.record_agent_event(other) {
                    self.insert_entry(&entry);
                }
                self.drain_streams(terminal)?;
                Ok(true)
            }
        }
    }

    pub(super) fn drain_streams<B: Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
    ) -> Result<bool, B::Error> {
        let width = terminal.size()?.width as usize;
        let reasoning_drained = self.chat.drain_stream(width, StreamKind::Reasoning);
        let assistant_drained = self.chat.drain_stream(width, StreamKind::Assistant);
        Ok(reasoning_drained || assistant_drained)
    }

    /// Appends one provider delta through the hold/pacer and commits renderable lines.
    fn receive_stream_delta<B: Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
        kind: StreamKind,
        text: &str,
    ) -> Result<bool, B::Error> {
        if self.chat.streams.push_delta(kind, text, Instant::now()) {
            Ok(self
                .chat
                .drain_stream(terminal.size()?.width as usize, kind))
        } else {
            Ok(false)
        }
    }

    /// Releases held text and refreshes the partial-line preview on the shared
    /// stream UI cadence.
    pub(super) fn drain_stream_tick(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> std::io::Result<bool> {
        let now = Instant::now();
        if self
            .chat
            .streams
            .stream_tick_deadline
            .is_none_or(|deadline| now < deadline)
        {
            return Ok(false);
        }
        self.chat.streams.on_tick(now);
        let Some(kind) = self.chat.streams.current_stream_kind else {
            return Ok(false);
        };
        // Mode changes can release text before this tick. Drain pending text
        // even when the pacer itself had nothing to release.
        let width = terminal.size()?.width as usize;
        let drained = self.chat.drain_stream(width, kind);
        let preview_changed = self.chat.refresh_stream_preview(width, kind);
        Ok(drained || preview_changed)
    }

    pub(super) fn record_agent_event(&mut self, event: ViewModelEvent) -> Option<Entry> {
        match event {
            ViewModelEvent::RunStarted => {
                self.usage.live_stream.clear();
                None
            }
            ViewModelEvent::StepStarted(step) => {
                self.usage.live_stream.clear();
                self.chat.reset_streams();
                self.turn.provider_attempt_mut().begin(self.chat.len());
                self.chat.reasoning.begin_step();
                self.begin_provider_turn_ui();
                self.chat.tools.clear();
                self.turn.start_loading_if_needed();
                self.set_status(format!("running step {step}"));
                None
            }
            ViewModelEvent::ToolStarted { call_id, card } => {
                self.chat.card_started(&call_id);
                self.chat.tools.started(call_id, card);
                None
            }
            ViewModelEvent::ToolDetached { call_id } => {
                self.chat.tools.detach(call_id);
                None
            }
            ViewModelEvent::ToolUpdated { call_id, card } => {
                self.chat.tools.updated(call_id, card);
                None
            }
            ViewModelEvent::ToolCallUpdated {
                index,
                call_id,
                card,
            } => {
                self.chat.tools.preview(index, call_id, card);
                None
            }
            ViewModelEvent::ToolCallProposed { call_id, card } => {
                self.chat.tools.preview_call(call_id, card);
                None
            }
            ViewModelEvent::ProviderStreamReset(reason) => {
                self.reset_provider_attempt_stream(ProviderRetryHint { reason, wait: None });
                self.usage.live_stream.clear();
                None
            }
            ViewModelEvent::ProviderRetry => {
                self.usage.live_stream.clear();
                None
            }
            ViewModelEvent::OutputDelta(_) | ViewModelEvent::ReasoningDelta(_) => None,
            // For a run's journal: the daemon counts the session's usage.
            ViewModelEvent::Usage(_) | ViewModelEvent::ModelCallCompleted(_) => None,
            ViewModelEvent::LiveOutputText(text) => {
                self.usage.live_stream.add_output_text(&text);
                None
            }
            ViewModelEvent::ContextUsage(usage) => {
                self.info.services.diagnostics.record_context(usage.clone());
                self.usage.current_context = Some(usage);
                None
            }
            ViewModelEvent::ToolFinished {
                call_id,
                mut presentation,
                image_asset,
            } => {
                let command = match &presentation {
                    rho_protocol::display::Presentation::Card(card)
                    | rho_protocol::display::Presentation::SummaryCard(card) => {
                        match &card.header {
                            rho_protocol::display::ToolHeader::Shell { command, .. } => {
                                command.as_deref()
                            }
                            rho_protocol::display::ToolHeader::Call { .. }
                            | rho_protocol::display::ToolHeader::StatusFirst { .. } => None,
                            // `Unknown`, or a dialect a newer protocol adds.
                            _ => None,
                        }
                    }
                    rho_protocol::display::Presentation::Notification(_) => None,
                };
                self.refresh_git_after_command(command);
                self.chat.card_finished(&call_id);
                let expanded = self.chat.tools.finished(&call_id);
                self.turn
                    .set_activity_phase(if self.chat.tools.is_running() {
                        ActivityPhase::RunningTool
                    } else {
                        ActivityPhase::Starting
                    });
                let image =
                    image_asset
                        .as_ref()
                        .and_then(|asset| match self.load_feed_image(asset) {
                            Ok(image) => image,
                            Err(error) => {
                                if let rho_protocol::display::Presentation::Card(card)
                                | rho_protocol::display::Presentation::SummaryCard(card) =
                                    &mut presentation
                                {
                                    card.push_fact(rho_protocol::display::ToolFact::Error {
                                        text: format!("image preview unavailable: {error}"),
                                    });
                                }
                                None
                            }
                        });
                Some(Entry::Tool(ToolEntry::new(
                    presentation,
                    expanded,
                    image,
                    None,
                )))
            }
        }
    }

    pub(super) fn insert_entry(&mut self, entry: &Entry) {
        self.chat.record(entry.clone());
    }

    /// Inserts `notice`, unless it is the last thing said, shown or still
    /// waiting for the open message to end.
    pub(super) fn insert_notice_once(&mut self, notice: &str) {
        let last = self
            .chat
            .streams
            .pending_notices
            .last()
            .or_else(|| match self.chat.last() {
                Some(Entry::Notice(text)) => Some(text),
                _ => None,
            });
        if last.is_none_or(|text| text != notice) {
            self.insert_entry(&Entry::Notice(notice.into()));
        }
    }

    /// Says that `what` failed with `error`, unless the last line does.
    pub(super) fn insert_failure(&mut self, what: &str, error: &anyhow::Error) {
        let error = failed(what, error);
        if !matches!(self.chat.last(), Some(Entry::Error(last)) if *last == error) {
            self.insert_entry(&Entry::Error(error));
        }
    }

    /// Show ephemeral status feedback.
    ///
    /// Always records the latest status text. Actionable feedback also opens a
    /// short-lived top-right toast; routine mode labels and progress (for
    /// example `ready`, `running`, `running step N`) stay silent so they do not
    /// spam the corner.
    pub(super) fn set_status(&mut self, status: impl AsRef<str>) {
        self.write_status(status.as_ref(), /*allow_toast*/ true);
    }

    /// Record status without a toast. Use for picker titles and other mode
    /// labels that are already visible in the composer UI.
    pub(super) fn set_status_quiet(&mut self, status: impl AsRef<str>) {
        self.write_status(status.as_ref(), /*allow_toast*/ false);
    }

    /// Record status from an event the person did not cause, such as a turn
    /// resting. Actionable feedback still opens a toast, but a routine label
    /// like `ready` leaves up the toast of something the person just did.
    pub(super) fn set_background_status(&mut self, status: impl AsRef<str>) {
        let status = status.as_ref();
        if super::status_overlay::should_toast(status) {
            self.set_status(status);
        } else {
            self.status_source = super::StatusSource::Other;
            self.last_status = status.to_string();
        }
    }

    /// Put up the tool-source loading indicator and record that it is ours, so the
    /// hydrate poll can retire it later without matching on its wording.
    pub(super) fn set_tool_sources_loading_status(&mut self) {
        self.set_status("loading external tools");
        self.status_source = super::StatusSource::ToolSourcesLoading;
    }

    /// Says that the session follows its restarted daemon again, which a turn
    /// that starts leaves up.
    pub(super) fn set_reconnected_status(&mut self, status: impl AsRef<str>) {
        self.set_status(status);
        self.status_source = super::StatusSource::Reconnected;
    }

    /// Says `status` until the next key.
    pub(super) fn notify_until_next_key(&mut self, status: impl AsRef<str>) {
        self.set_status(status);
        self.status_source = super::StatusSource::UntilNextKey;
    }

    /// Takes down what [`Self::notify_until_next_key`] said, once `event` is a
    /// key.
    pub(super) fn end_key_notice(&mut self, event: &crossterm::event::Event) {
        if self.status_source == super::StatusSource::UntilNextKey && event.is_key_press() {
            self.set_status("");
        }
    }

    fn write_status(&mut self, status: &str, allow_toast: bool) {
        // Any other status takes ownership, including a clear.
        self.status_source = super::StatusSource::Other;
        if status.is_empty() {
            self.last_status.clear();
            self.status_overlay = None;
            return;
        }
        self.last_status = status.to_string();
        if allow_toast && super::status_overlay::should_toast(status) {
            self.status_overlay = Some(super::status_overlay::StatusOverlay::new(
                status,
                super::status_overlay::tone_for_message(status),
                Instant::now(),
            ));
        } else {
            // Drop a prior toast when entering a silent mode label.
            self.status_overlay = None;
        }
    }

    /// Latest status text, or empty when none is set.
    pub(super) fn status(&self) -> &str {
        &self.last_status
    }

    /// Show ephemeral feedback as a status toast only (no transcript notice).
    pub(super) fn notify_status(&mut self, status: impl AsRef<str>) {
        self.set_status(status);
    }

    fn reset_provider_attempt_stream(&mut self, retry: ProviderRetryHint) {
        self.chat.reset_streams();
        self.chat.tools.clear();
        let attempt = self.turn.provider_attempt_mut();
        if self
            .chat
            .change_entries(|transcript| attempt.reset_output(transcript))
        {
            self.chat.images_mut().clear();
        }
        self.set_status(retry.status_label());
        self.turn.set_provider_retry(retry, Instant::now());
    }
}

#[cfg(test)]
#[path = "transcript_events_tests.rs"]
mod tests;
