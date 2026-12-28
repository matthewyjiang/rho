//! Live-turn UI: provider attempt, activity, spinner, and in-flight tools.

use std::time::{Duration, Instant};

use rho_protocol::display::ToolCard;
use rho_sdk::ToolCallId;

use crate::tui::{
    activity::{ActivityPhase, LoadingSpinner, PendingRetry, ProviderRetryHint},
    provider_attempt::ProviderAttempt,
    reasoning_phase::ReasoningPhase,
    tool_call_batch::{LiveToolKey, ToolCallBatch},
    ToolEntry,
};

/// TUI session phase. `ProviderTurn` follows the session's running turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) enum SessionUiPhase {
    #[default]
    Idle,
    ProviderTurn,
}

impl SessionUiPhase {
    pub(in crate::tui) const fn is_busy(self) -> bool {
        !matches!(self, Self::Idle)
    }

    pub(in crate::tui) const fn is_provider_turn(self) -> bool {
        matches!(self, Self::ProviderTurn)
    }

    /// Esc on the composer aborts this phase.
    pub(in crate::tui) const fn esc_aborts_operation(self) -> bool {
        matches!(self, Self::ProviderTurn)
    }

    pub(in crate::tui) const fn busy_status_label(self) -> &'static str {
        if self.is_busy() {
            "running"
        } else {
            "ready"
        }
    }
}

/// Live-turn UI: provider attempt, activity, spinner, and in-flight tools.
#[derive(Default)]
pub(in crate::tui) struct TurnUi {
    current_turn_start: Option<usize>,
    /// How many rows there were as they were last closed.
    closed_rows: Option<usize>,
    provider_attempt: ProviderAttempt,
    reasoning_phase: ReasoningPhase,
    session_ui: SessionUiPhase,
    activity_phase: ActivityPhase,
    /// Whether the turn waits in line for a slot. Kept beside the phase,
    /// which goes on from where it was once the turn has its slot, and which
    /// an event sent before the wait may still set.
    queued: bool,
    /// Structured retry context while [`ActivityPhase::RetryingProvider`].
    /// With when its wait ends, if the hint says how long it is.
    provider_retry: Option<(ProviderRetryHint, Option<Instant>)>,
    loading_spinner: LoadingSpinner,
    tool_calls: ToolCallBatch,
    /// Set when any input path confirms or denies a pending approval; the
    /// running event loop takes it once to report the turn as working again.
    approval_resolved: bool,
}

impl TurnUi {
    pub(in crate::tui) fn mark_approval_resolved(&mut self) {
        self.approval_resolved = true;
    }

    pub(in crate::tui) fn take_approval_resolved(&mut self) -> bool {
        std::mem::take(&mut self.approval_resolved)
    }

    pub(in crate::tui) fn current_turn_start(&self) -> Option<usize> {
        self.current_turn_start
    }

    pub(in crate::tui) fn set_current_turn_start(&mut self, start: Option<usize>) {
        self.current_turn_start = start;
    }

    /// Closes the `rows` shown so far, as their turn ended or a row that ended
    /// the last one went elsewhere.
    pub(in crate::tui) fn close_rows(&mut self, rows: usize) {
        self.closed_rows = Some(rows);
    }

    /// Forgets the closed rows, as they were cleared.
    pub(in crate::tui) fn reopen_rows(&mut self) {
        self.closed_rows = None;
    }

    /// Whether the last of `rows` is closed, so that more text starts a row of
    /// its own.
    pub(in crate::tui) fn last_row_closed(&self, rows: usize) -> bool {
        self.closed_rows == Some(rows)
    }

    pub(in crate::tui) fn provider_attempt_mut(&mut self) -> &mut ProviderAttempt {
        &mut self.provider_attempt
    }

    pub(in crate::tui) fn reasoning_phase(&self) -> &ReasoningPhase {
        &self.reasoning_phase
    }

    pub(in crate::tui) fn reasoning_phase_mut(&mut self) -> &mut ReasoningPhase {
        &mut self.reasoning_phase
    }

    pub(in crate::tui) fn session_ui(&self) -> SessionUiPhase {
        self.session_ui
    }

    pub(in crate::tui) fn is_busy(&self) -> bool {
        self.session_ui.is_busy()
    }

    pub(in crate::tui) fn is_provider_turn(&self) -> bool {
        self.session_ui.is_provider_turn()
    }

    pub(in crate::tui) fn enter_provider_turn(&mut self) {
        self.session_ui = SessionUiPhase::ProviderTurn;
    }

    pub(in crate::tui) fn end_busy(&mut self) {
        self.session_ui = SessionUiPhase::Idle;
    }

    pub(in crate::tui) fn activity_phase(&self) -> ActivityPhase {
        self.activity_phase
    }

    pub(in crate::tui) fn set_activity_phase(&mut self, phase: ActivityPhase) {
        if !matches!(phase, ActivityPhase::RetryingProvider) {
            self.provider_retry = None;
        }
        self.activity_phase = phase;
    }

    pub(in crate::tui) fn is_queued(&self) -> bool {
        self.queued
    }

    pub(in crate::tui) fn set_queued(&mut self, queued: bool) {
        self.queued = queued;
    }

    pub(in crate::tui) fn provider_retry_at(&self, now: Instant) -> Option<PendingRetry> {
        let (hint, until) = self.provider_retry?;
        let left = until
            .map(|until| until.saturating_duration_since(now))
            .filter(|left| !left.is_zero());
        Some(PendingRetry { hint, left })
    }

    /// Notes the retry the turn waits for from `now` on.
    pub(in crate::tui) fn set_provider_retry(&mut self, retry: ProviderRetryHint, now: Instant) {
        self.provider_retry = Some((retry, retry.wait.and_then(|wait| now.checked_add(wait))));
    }

    pub(in crate::tui) fn elapsed_at(&self, now: Instant) -> Option<Duration> {
        self.loading_spinner.elapsed_at(now)
    }

    pub(in crate::tui) fn loading_spinner(&self) -> &LoadingSpinner {
        &self.loading_spinner
    }

    pub(in crate::tui) fn start_loading(&mut self) {
        self.loading_spinner.start();
    }

    /// Starts the turn's clock at `since`, as for a turn already under way
    /// when the TUI began following it.
    pub(in crate::tui) fn start_loading_at(&mut self, since: Instant) {
        self.loading_spinner.start_at(since);
    }

    pub(in crate::tui) fn start_loading_if_needed(&mut self) {
        self.loading_spinner.start_if_needed();
    }

    pub(in crate::tui) fn stop_loading(&mut self) {
        self.loading_spinner.stop();
    }

    pub(in crate::tui) fn tool_calls(&self) -> &ToolCallBatch {
        &self.tool_calls
    }

    /// Mutable tool-batch access for map/preview surgery outside batch lifecycle.
    pub(in crate::tui) fn tool_calls_mut(&mut self) -> &mut ToolCallBatch {
        &mut self.tool_calls
    }

    pub(in crate::tui) fn clear_tool_calls(&mut self) {
        self.tool_calls.clear();
    }

    pub(in crate::tui) fn interrupted_tool_entries(&self) -> Vec<(LiveToolKey, ToolEntry)> {
        self.tool_calls.interrupted_entries()
    }

    pub(in crate::tui) fn tool_started(&mut self, call_id: ToolCallId, card: ToolCard) {
        self.tool_calls.started(call_id, card);
    }

    pub(in crate::tui) fn tool_detached(&mut self, call_id: ToolCallId) {
        self.tool_calls.detach(call_id);
    }

    pub(in crate::tui) fn tool_updated(&mut self, call_id: ToolCallId, card: ToolCard) {
        self.tool_calls.updated(call_id, card);
    }

    pub(in crate::tui) fn tool_call_preview(
        &mut self,
        index: usize,
        call_id: Option<ToolCallId>,
        card: Option<ToolCard>,
    ) {
        self.tool_calls.preview(index, call_id, card);
    }

    pub(in crate::tui) fn tool_call_proposed(&mut self, call_id: ToolCallId, card: ToolCard) {
        self.tool_calls.preview_call(call_id, card);
    }

    pub(in crate::tui) fn tool_finished(&mut self, call_id: &ToolCallId) -> bool {
        self.tool_calls.finished(call_id)
    }

    pub(in crate::tui) fn latest_tool_mut(&mut self) -> Option<&mut ToolEntry> {
        self.tool_calls.latest_mut()
    }
}
