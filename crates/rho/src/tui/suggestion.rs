//! The session's suggested next message, which the empty message box shows
//! until something is typed. `Tab` puts it in the box; it is never sent, and
//! never saved as a draft before that.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Span;

use super::{
    composer_buffer::Fragment, display_width, truncate_one_line, App, ComposerMode, Theme,
};

const KEY: &str = "Tab";
/// Blank cells that stay between a long suggestion and [`KEY`].
const GAP: usize = 2;

/// `suggestion` cut to one row of `width` cells, with [`KEY`] at its right
/// edge.
pub(super) fn suggestion_spans(suggestion: &str, width: usize) -> [Span<'static>; 3] {
    let key_width = display_width(KEY);
    let text = truncate_one_line(suggestion, width.saturating_sub(key_width + GAP));
    let blank = width.saturating_sub(display_width(&text) + key_width);
    [
        Span::styled(text, Theme::dim()),
        Span::raw(" ".repeat(blank)),
        Span::styled(KEY, Theme::text()),
    ]
}

impl App {
    /// The suggestion while `Tab` takes it, and so while the message box
    /// shows it: not beside anything that has the keyboard or `Tab` first,
    /// nor while a message still waits to be sent, which the next one sent
    /// would set going.
    pub(super) fn offered_suggestion(&self) -> Option<&str> {
        let offered = matches!(self.input_ui.request_or_composer(), ComposerMode::Input)
            && !self.input_ui.has_pending_draft()
            && !self.surfaces.has_keyboard()
            && !self.is_ui_busy()
            && self.pending.is_empty()
            && self.held_turns.is_empty();
        self.suggestion.as_deref().filter(|_| offered)
    }

    /// `Tab` in the empty message box types the suggestion.
    pub(super) fn handle_suggestion_key(&mut self, key: KeyEvent, now: Instant) -> bool {
        if key.code != KeyCode::Tab || !key.modifiers.is_empty() {
            return false;
        }
        let Some(suggestion) = self.offered_suggestion().map(str::to_owned) else {
            return false;
        };
        self.ctrl_c_streak = 0;
        if self.input_ui.key_meant_for_closed_request(now) {
            return true;
        }
        self.reset_input_history_navigation();
        self.input_ui
            .buffer_mut()
            .replace_range_as_own_step(0..0, Fragment::plain(suggestion));
        self.input_changed();
        self.input_ui.set_command_palette_dismissed(true);
        self.input_ui.set_file_palette_dismissed(true);
        true
    }
}

#[cfg(test)]
#[path = "suggestion_tests.rs"]
mod tests;
