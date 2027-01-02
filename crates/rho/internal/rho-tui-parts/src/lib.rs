//! Terminal parts shared by built-in views. Input targets belong to the paint pass.
use ratatui::{
    layout::{Position, Rect},
    style::{Color, Style},
    text::Line,
};

/// A clickable action must also be reachable from the keyboard. The host
/// supplies its own shortcut type, including any context needed to reach it.
pub trait Action {
    type Key;
    fn key(&self) -> Self::Key;
}

/// Targets are recorded in paint order, so the last one covering a cell wins.
#[derive(Clone, Debug)]
pub struct Hits<T: Action>(Vec<(Rect, T)>);

impl<T: Action> Default for Hits<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: Action> Hits<T> {
    pub fn push_row(&mut self, area: Rect, row: usize, target: T) {
        if row < usize::from(area.height) {
            self.push(
                Rect::new(area.x, area.y + row as u16, area.width, 1),
                target,
            );
        }
    }

    pub fn push(&mut self, area: Rect, target: T) {
        self.0.push((area, target));
    }

    pub fn at(&self, position: Position) -> Option<&T> {
        self.0
            .iter()
            .rev()
            .find(|(area, _)| area.contains(position))
            .map(|(_, target)| target)
    }
}

/// How a selected or hovered row looks.
#[derive(Clone, Copy, Debug, Default)]
pub struct RowFill {
    pub style: Style,
    /// The color of dim text, and the one it takes to be read on the fill.
    pub dim: Option<(Color, Color)>,
}

impl RowFill {
    fn recolor(self, line: &mut Line<'_>) {
        let Some((dim, readable)) = self.dim else {
            return;
        };
        let spans = line.spans.iter_mut().map(|span| &mut span.style);
        for style in std::iter::once(&mut line.style).chain(spans) {
            if style.fg == Some(dim) {
                style.fg = Some(readable);
            }
        }
    }
}

mod list;
pub use list::{List, Scroll, Viewport};

mod pane;
pub use pane::Pane;
