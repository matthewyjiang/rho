use super::{App, HistoryScroll};

impl App {
    pub(super) fn is_ui_busy(&self) -> bool {
        self.turn.is_busy()
    }

    /// True during an active provider turn.
    pub(super) fn is_provider_turn_ui(&self) -> bool {
        self.turn.is_provider_turn()
    }

    pub(super) fn busy_status_label(&self) -> &'static str {
        self.turn.session_ui().busy_status_label()
    }

    pub(super) fn begin_provider_turn_ui(&mut self) {
        self.turn_finished_attention = false;
        self.turn.enter_provider_turn();
    }

    pub(super) fn end_busy_ui(&mut self) {
        // Live stream estimates are display-only for the in-flight provider
        // attempt. Drop them when the turn is no longer busy so statusline cost
        // returns to the durable ledger (plus claimed subagent totals).
        self.usage.live_stream.clear();
        self.turn.end_busy();
    }

    /// End-of-turn cleanup for a provider turn that produced a response. Flags
    /// the jump chip when the user is scrolled away; failed, cancelled, and
    /// abandoned turns use [`Self::end_busy_ui`] and stay neutral.
    pub(super) fn end_provider_turn_ui(&mut self) {
        self.end_busy_ui();
        if !matches!(self.chat.viewport.scroll(), HistoryScroll::Bottom) {
            self.turn_finished_attention = true;
        }
    }

    pub(super) fn clear_transient_key_state(&mut self) {
        self.input_ui.clear_transient_edit_state();
        self.ctrl_c_streak = 0;
    }
}

#[cfg(test)]
#[path = "run_lifecycle_tests.rs"]
mod tests;
