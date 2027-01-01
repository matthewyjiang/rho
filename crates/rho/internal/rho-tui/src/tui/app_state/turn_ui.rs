//! Live-turn UI: provider attempt, activity and spinner.

use std::time::{Duration, Instant};

use crate::tui::{
    activity::{ActivityPhase, LoadingSpinner, PendingRetry, ProviderRetryHint},
    provider_attempt::ProviderAttempt,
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

/// Live-turn UI: provider attempt, activity and spinner.
#[derive(Default)]
pub(in crate::tui) struct TurnUi {
    provider_attempt: ProviderAttempt,
    session_ui: SessionUiPhase,
    stop_until: Option<Instant>,
    activity_phase: ActivityPhase,
    /// Whether the turn waits in line for a slot. Kept beside the phase,
    /// which goes on from where it was once the turn has its slot, and which
    /// an event sent before the wait may still set.
    queued: bool,
    /// Structured retry context while [`ActivityPhase::RetryingProvider`].
    /// With when its wait ends, if the hint says how long it is.
    provider_retry: Option<(ProviderRetryHint, Option<Instant>)>,
    loading_spinner: LoadingSpinner,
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

    pub(in crate::tui) fn provider_attempt_mut(&mut self) -> &mut ProviderAttempt {
        &mut self.provider_attempt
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
        self.stop_until = None;
        self.session_ui = SessionUiPhase::Idle;
    }

    pub(in crate::tui) fn arm_stop(&mut self, now: Instant) {
        // Match the Escape confirmation window in Rho UI.
        self.stop_until = Some(now + Duration::from_secs(2));
    }

    pub(in crate::tui) fn stop_armed(&self, now: Instant) -> bool {
        self.stop_until.is_some_and(|until| now < until)
    }

    pub(in crate::tui) fn take_stop_confirmation(&mut self, now: Instant) -> bool {
        self.stop_until.take().is_some_and(|until| now < until)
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
}
