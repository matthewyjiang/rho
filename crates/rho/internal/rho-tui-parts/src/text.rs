//! Text that scrolls. It wraps again only when its width or its look changes.
use std::ops::Range;

use ratatui::{text::Line, Frame};

use crate::{Pane, Scroll};

#[derive(Default)]
pub struct Text {
    lines: Vec<Line<'static>>,
    /// The width and the look of `lines`.
    wrapped: Option<(usize, u64)>,
    pub scroll: Scroll,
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
            self.lines = wrap(width);
            self.wrapped = Some((width, look));
        }
    }

    pub fn draw(&mut self, frame: &mut Frame<'_>, pane: &Pane, reveal: Option<Range<usize>>) {
        let height = usize::from(pane.body.height);
        let visible = self.scroll.visible(self.lines.len(), height, reveal);
        pane.lines(frame, &self.lines[visible]);
    }
}
