//! History scrolling, scrollbar chrome, and jump-to-bottom for the transcript view.

use std::time::Instant;

use crossterm::event::KeyEvent;
use ratatui::{
    backend::Backend,
    text::{Line, Span},
    Terminal,
};

use rho_sessions::keybindings::ReservedComposerKey;

use super::{
    activity, history_cache::HistoryRenderSettings, screen_layout::ScreenLayout, App, ComposerMode,
    HistoryScroll, HistoryScrollbar, Theme, HISTORY_SCROLLBAR_REVEAL_DURATION,
};

impl App {
    pub(super) fn scroll_history_to_bottom(&mut self) {
        self.history.scroll_to_bottom();
    }

    pub(super) fn scroll_history_lines(
        &mut self,
        layout: &ScreenLayout,
        settings: HistoryRenderSettings,
        delta: isize,
    ) {
        if self.history.scroll() == HistoryScroll::Top && delta <= 0 {
            return;
        }
        let content_height = layout.history_content.height as usize;
        let history_len = layout.history_len;
        let start = self.visible_history_start(history_len, content_height);
        let mut added = 0;
        if delta < 0 && self.history.has_unmeasured_prefix() {
            let missing = delta.unsigned_abs().saturating_sub(start);
            if missing > 0 {
                // One extra pane so the next wheel ticks do not wrap immediately.
                let rows = missing.max(content_height);
                added = self.measure_older_rows(settings, |_, added| added >= rows);
            }
        }
        self.history
            .scroll_chrome_mut()
            .scroll_by(history_len + added, content_height, delta);
    }

    pub(super) fn reveal_history_scrollbar(&mut self, now: Instant) {
        self.history
            .reveal_scrollbar(now, HISTORY_SCROLLBAR_REVEAL_DURATION);
    }

    pub(super) fn hide_history_scrollbar(&mut self) {
        self.history.hide_scrollbar();
    }

    /// The bar waits until every row is measured: before that, its thumb would
    /// shrink and drift with nobody scrolling.
    pub(super) fn should_render_history_scrollbar(&self, now: Instant) -> bool {
        !self.history.has_unmeasured_prefix() && self.history.should_render_scrollbar(now)
    }

    pub(super) fn update_history_scrollbar_hover(
        &mut self,
        scrollbar: Option<HistoryScrollbar>,
        column: u16,
        row: u16,
    ) {
        self.history
            .scroll_chrome_mut()
            .update_hover(scrollbar, column, row);
    }

    pub(super) fn clamp_history_scroll_for_terminal<B: Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
    ) -> Result<(), B::Error> {
        // The next frame holds the selected card in place, within the
        // transcript's new length. Clamping first could let go of it.
        if matches!(self.input_ui.composer(), ComposerMode::Cards(_)) {
            return Ok(());
        }
        let size = terminal.size()?;
        let area = ratatui::layout::Rect::new(0, 0, size.width, size.height);
        let ctx = self.frame_context(area);
        self.history
            .scroll_chrome_mut()
            .clamp(ctx.history_len, ctx.layout.history_content.height as usize);
        Ok(())
    }

    pub(super) fn jump_to_bottom_line(&self, width: usize) -> Line<'static> {
        let state = self.jump_chip_state();
        let text = self.jump_to_bottom_text(width, state);
        let binding = self.jump_to_bottom_binding().unwrap_or_default();
        let Some(action) = text.strip_suffix(&binding) else {
            return Line::styled(text, Theme::jump_to_bottom());
        };
        let action_style = if state.is_attention() {
            Theme::jump_to_bottom_attention()
        } else {
            Theme::jump_to_bottom()
        };
        Line::from(vec![
            Span::styled(action.to_string(), action_style),
            Span::styled(binding, Theme::jump_to_bottom_shortcut()),
        ])
    }

    /// What the jump chip should say right now. Only meaningful when the chip
    /// is visible (history scrolled away from bottom).
    pub(super) fn jump_chip_state(&self) -> activity::JumpChipState {
        if matches!(self.history.scroll(), HistoryScroll::Bottom) {
            return activity::JumpChipState::Neutral;
        }
        match self.input_ui.request_or_composer() {
            ComposerMode::Approval(_) => activity::JumpChipState::ApprovalNeeded,
            ComposerMode::Questionnaire(_) | ComposerMode::SecretAsk(_) => {
                activity::JumpChipState::InputNeeded
            }
            _ if self.turn_finished_attention => activity::JumpChipState::ResponseReady,
            _ => activity::JumpChipState::Neutral,
        }
    }

    /// Expire the response-ready cue once the user is back at bottom. Called
    /// per frame so every scroll path (keys, wheel, drag, jump) clears it
    /// without each having to know about the flag.
    pub(super) fn settle_turn_finished_attention(&mut self) {
        if self.history.scroll() == HistoryScroll::Bottom {
            self.turn_finished_attention = false;
        }
    }

    /// The key that goes to the end; `None` while an approval uses it.
    fn jump_to_bottom_binding(&self) -> Option<String> {
        let binding = &self.info.runtime.keybindings.jump_to_bottom;
        (!self.is_approvals_own(binding.key())).then(|| binding.to_string())
    }

    pub(super) fn jump_to_bottom_text(
        &self,
        width: usize,
        state: activity::JumpChipState,
    ) -> String {
        activity::jump_to_bottom_text(
            width,
            self.jump_to_bottom_binding().as_deref(),
            /*alongside_activity*/ self.activity_status().is_some(),
            state,
        )
    }

    pub(super) fn handle_history_key<B: Backend>(
        &mut self,
        key: KeyEvent,
        terminal: &mut Terminal<B>,
    ) -> Result<bool, B::Error> {
        // Minimal mode leaves scrolling to the terminal's scrollback.
        if self.window.panel().is_some()
            || self.input_ui.composer().is_centered_overlay()
            || self.terminal_owns_scrollback()
            || self.is_approvals_own(key)
        {
            return Ok(false);
        }
        // Before paging, which takes PgUp and PgDn with any modifier.
        if let Some(jump) = self.history_jump(key) {
            let size = terminal.size()?;
            let area = ratatui::layout::Rect::new(0, 0, size.width, size.height);
            self.jump_history(area, jump);
            self.input_ui.clear_paste_burst();
            self.ctrl_c_streak = 0;
            return Ok(true);
        }
        if self.info.runtime.keybindings.jump_to_bottom.matches(key) {
            self.scroll_history_to_bottom();
            self.input_ui.clear_paste_burst();
            self.ctrl_c_streak = 0;
            return Ok(true);
        }
        match ReservedComposerKey::from_key(key) {
            Some(
                direction @ (ReservedComposerKey::HistoryPageUp
                | ReservedComposerKey::HistoryPageDown),
            ) => {
                let size = terminal.size()?;
                let area = ratatui::layout::Rect::new(0, 0, size.width, size.height);
                let ctx = self.frame_context(area);
                self.reveal_history_scrollbar(Instant::now());
                self.history.set_scrollbar_drag(None);
                let page = (ctx.layout.history_content.height as usize).max(1) as isize;
                let delta = if direction == ReservedComposerKey::HistoryPageUp {
                    -page
                } else {
                    page
                };
                self.scroll_history_lines(&ctx.layout, ctx.settings, delta);
                self.input_ui.clear_paste_burst();
                self.ctrl_c_streak = 0;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}
