//! Keys that go from message to message, and to the start of the session.

use std::time::Instant;

use crossterm::event::KeyEvent;
use ratatui::layout::Rect;

use super::{frame_context::FrameContext, older_rows::Wanted, App, Entry, HistoryScroll};

/// Where a key takes the transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HistoryJump {
    Top,
    PreviousMessage,
    NextMessage,
}

impl App {
    pub(super) fn history_jump(&self, key: KeyEvent) -> Option<HistoryJump> {
        let keys = &self.info.runtime.keybindings;
        [
            (&keys.jump_to_top, HistoryJump::Top),
            (&keys.previous_message, HistoryJump::PreviousMessage),
            (&keys.next_message, HistoryJump::NextMessage),
        ]
        .into_iter()
        .find_map(|(binding, jump)| binding.as_ref()?.matches(key).then_some(jump))
    }

    /// Whether `key` is bound to a jump in the history, to its end too.
    pub(super) fn is_history_jump(&self, key: KeyEvent) -> bool {
        self.info.runtime.keybindings.jump_to_bottom.matches(key)
            || self.history_jump(key).is_some()
    }

    /// Goes to the start, or puts a message the person sent on the first row.
    /// The view stays there while a reply streams in, except past the last
    /// message, where it follows the end again.
    pub(super) fn jump_history(&mut self, area: Rect, jump: HistoryJump) {
        self.chat.reveal_scrollbar(Instant::now());
        self.chat.viewport.set_drag(None);
        match jump {
            HistoryJump::Top if self.has_earlier_history() => self
                .info
                .session
                .daemon
                .load_history(super::daemon_session::Load::Start),
            HistoryJump::Top => {
                let ctx = self.frame_context(area);
                if !fits(&ctx) {
                    self.chat.viewport.restore(HistoryScroll::Top);
                }
            }
            // Nothing is above it.
            HistoryJump::PreviousMessage if self.chat.viewport.scroll() == HistoryScroll::Top => {}
            HistoryJump::PreviousMessage => self.go_to(Wanted::PreviousMessage, area),
            HistoryJump::NextMessage => {
                let ctx = self.frame_context(area);
                let height = usize::from(ctx.layout.history_content.height);
                let start = self.visible_history_start(ctx.history_len, height);
                let last_top = ctx.history_len.saturating_sub(height);
                let next = self.message_rows(&ctx).find(|line| *line > start);
                match next.filter(|line| *line < last_top) {
                    Some(line) => self.show_from_message(&ctx, line),
                    None => self.chat.scroll_to_bottom(),
                }
            }
        }
    }

    /// Goes to the message before the view, if a measured row has one.
    pub(super) fn reach_previous_message(&mut self, ctx: &FrameContext) -> bool {
        let height = usize::from(ctx.layout.history_content.height);
        let start = self.visible_history_start(ctx.history_len, height);
        let line = self.message_rows(ctx).rev().find(|line| *line < start);
        if let Some(line) = line {
            self.show_from_message(ctx, line);
        }
        line.is_some()
    }

    fn show_from_message(&mut self, ctx: &FrameContext, line: usize) {
        if !fits(ctx) {
            self.chat
                .viewport
                .restore(HistoryScroll::Manual { top_line: line });
        }
    }

    /// First row of each message in the document `ctx` was laid out from.
    fn message_rows(&self, ctx: &FrameContext) -> impl DoubleEndedIterator<Item = usize> + '_ {
        let header = ctx.header_len;
        let rows = self.chat.lines();
        self.chat
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, entry)| matches!(entry, Entry::User(_)))
            .filter_map(|(index, _)| rows.entry_line_range(index))
            .map(move |range| header + range.start)
    }
}

/// With all of it on screen, every row already shows.
fn fits(ctx: &FrameContext) -> bool {
    ctx.history_len <= usize::from(ctx.layout.history_content.height)
}
