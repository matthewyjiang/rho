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
    /// Colors of text, each with the one it takes to be read on the fill.
    pub inks: [(Color, Color); 6],
}

impl RowFill {
    fn recolor(self, line: &mut Line<'_>) {
        let spans = line.spans.iter_mut().map(|span| &mut span.style);
        for style in std::iter::once(&mut line.style).chain(spans) {
            let ink = self.inks.iter().find(|(ink, _)| style.fg == Some(*ink));
            if let Some((_, readable)) = ink {
                style.fg = Some(*readable);
            }
        }
    }
}

mod list;
pub use list::{Item, List, Viewport};

mod notice;
pub use notice::{draw_notices, Notice, NoticeFrame};

mod scroll;
pub use scroll::Scroll;

mod scrollbar;
pub use scrollbar::{BarLook, Grab, Scrollbar};

mod selection;
pub use selection::{
    highlight_selection, screen_lines, DragSelection, SelectionBody, SelectionPosition,
    TextSelection,
};

mod text;
pub use text::Text;

mod pane;
pub use pane::{Pane, PaneLook};
