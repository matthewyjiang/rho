//! Keys that go from message to message, and to the start of the session.

use std::time::Instant;

use crossterm::event::KeyEvent;

use super::{frame_context::FrameContext, App, Entry, HistoryScroll};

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

    /// Goes to the start, or puts a message the person sent on the first row.
    /// The view stays there while a reply streams in, except past the last
    /// message, where it follows the end again.
    pub(super) fn jump_history(&mut self, ctx: &FrameContext, jump: HistoryJump) {
        self.reveal_history_scrollbar(Instant::now());
        self.history.set_scrollbar_drag(None);
        let height = ctx.layout.history_content.height as usize;
        let start = self.visible_history_start(ctx.history_len, height);
        let line = match jump {
            HistoryJump::Top => Some(0),
            HistoryJump::PreviousMessage => self.message_rows(ctx).rev().find(|line| *line < start),
            HistoryJump::NextMessage => self
                .message_rows(ctx)
                .find(|line| *line > start)
                .filter(|line| *line < ctx.history_len.saturating_sub(height)),
        };
        match line {
            // With all of it on screen, every row already shows.
            Some(line) if ctx.history_len > height => self
                .history
                .scroll_chrome_mut()
                .restore(HistoryScroll::Manual { top_line: line }),
            None if jump == HistoryJump::NextMessage => self.scroll_history_to_bottom(),
            _ => {}
        }
    }

    /// First row of each message in the document `ctx` was laid out from.
    fn message_rows(&self, ctx: &FrameContext) -> impl DoubleEndedIterator<Item = usize> + '_ {
        let header = ctx.header_len;
        let rows = self.history.lines();
        self.history
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, entry)| matches!(entry, Entry::User(_)))
            .filter_map(|(index, _)| rows.entry_line_range(index))
            .map(move |range| header + range.start)
    }
}
