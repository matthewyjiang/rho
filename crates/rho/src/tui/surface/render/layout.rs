//! Compose surface rows and keep the focused control's range in the same coordinates.

use super::{framed, side_by_side, wrapped, Block, Failure, Painter, Theme, MIN_FRAMED};
use ratatui::{
    style::Style,
    text::{Line, Span},
};

impl Block {
    pub(super) fn plain(lines: Vec<Line<'static>>) -> Self {
        Self { lines, focus: None }
    }

    pub(super) fn append(&mut self, other: Self) {
        if let Some(range) = other.focus {
            let top = self.lines.len();
            self.focus = Some(top + range.start..top + range.end);
        }
        self.lines.extend(other.lines);
    }

    /// Adds what failed checks say, in view with the control above them.
    pub(super) fn push_failures(&mut self, failures: &[Failure], width: usize) {
        let above = self.lines.len();
        for failure in failures {
            let style = if failure.blocks {
                Theme::error()
            } else {
                Theme::warning()
            };
            self.lines
                .extend(wrapped(&format!("! {}", failure.message), width, style));
        }
        if let Some(focus) = self.focus.as_mut().filter(|focus| focus.end == above) {
            focus.end = self.lines.len();
        }
    }

    pub(super) fn indented(mut self, indent: usize) -> Self {
        for line in &mut self.lines {
            line.spans.insert(0, Span::raw(" ".repeat(indent)));
        }
        self
    }

    pub(super) fn framed(mut self, width: usize, border: Style) -> Self {
        if width >= MIN_FRAMED {
            self.focus = self.focus.map(|range| range.start + 1..range.end + 1);
            self.lines = framed(self.lines, width, border);
        }
        self
    }

    pub(super) fn beside(columns: Vec<(usize, Self)>) -> Self {
        let focus = columns.iter().find_map(|(_, block)| block.focus.clone());
        let lines = side_by_side(
            columns
                .into_iter()
                .map(|(width, block)| (width, block.lines))
                .collect(),
        );
        Self { lines, focus }
    }
}

impl Painter<'_> {
    pub(super) fn control(&self, lines: Vec<Line<'static>>, focus: Option<usize>) -> Block {
        Block {
            focus: self.is_focused(focus).then_some(0..lines.len()),
            lines,
        }
    }
}
