//! Text that scrolls and can be selected. It wraps again only when its width or its look changes.
use std::ops::Range;

use ratatui::{
    layout::{Position, Rect},
    text::Line,
    Frame,
};

use crate::{DragSelection, Pane, Scroll, SelectionBody};

#[derive(Clone, Debug, Default)]
pub struct Text {
    lines: Vec<Line<'static>>,
    /// The width and the look of `lines`.
    wrapped: Option<(usize, u64)>,
    pub scroll: Scroll,
    selection: DragSelection,
    /// Where the last frame drew it.
    area: Rect,
}

impl Text {
    /// Wraps the text again at the next [`Self::wrap`].
    pub fn changed(&mut self) {
        self.wrapped = None;
    }

    /// Takes the lines `wrap` makes at `width`, where those at hand are for
    /// another width or `look`, such as a theme.
    pub fn wrap(
        &mut self,
        width: usize,
        look: u64,
        wrap: impl FnOnce(usize) -> Vec<Line<'static>>,
    ) {
        if self.wrapped != Some((width, look)) {
            let lines = wrap(width);
            self.wrapped = Some((width, look));
            // A text that is read again is often the same one.
            if lines != self.lines {
                self.lines = lines;
                self.selection.clear();
            }
        }
    }

    /// How many rows it takes at its width.
    pub fn height(&self) -> usize {
        self.lines.len()
    }

    /// Returns the rows in sight.
    pub fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        pane: &Pane,
        reveal: Option<Range<usize>>,
    ) -> Range<usize> {
        let height = usize::from(pane.body.height);
        let visible = self.scroll.visible(self.lines.len(), height, reveal);
        let top = visible.start;
        pane.lines(frame, &self.lines[visible.clone()]);
        self.selection.highlight(frame.buffer_mut(), pane.body, top);
        pane.bar(frame, pane.body, &mut self.scroll);
        self.area = pane.body;
        visible
    }

    /// Starts a selection, and drops the one before.
    pub fn press(&mut self, at: Position) {
        self.select(|selection, body| selection.press(body, at));
    }

    pub fn drag(&mut self, at: Position) {
        self.select(|selection, body| selection.drag(body, at));
    }

    /// The selected text, unless the pointer didn't move.
    pub fn release(&mut self, at: Position) -> Option<String> {
        self.select(|selection, body| selection.release(body, at))
    }

    fn select<T>(&mut self, act: impl FnOnce(&mut DragSelection, SelectionBody<'_>) -> T) -> T {
        let body = SelectionBody {
            area: self.area,
            top_line: self.scroll.top(),
            first_line: 0,
            lines: &self.lines,
            is_text: |_| true,
        };
        act(&mut self.selection, body)
    }
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
