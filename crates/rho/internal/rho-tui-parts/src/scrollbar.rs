//! A one-column scrollbar: where its thumb is, and which row a pointer on it
//! asks for.
use ratatui::{
    layout::{Position, Rect},
    style::Style,
    text::Span,
    Frame,
};

/// Styles are complete ones, so nothing of the cells below shows through.
#[derive(Clone, Copy, Debug, Default)]
pub struct BarLook {
    pub thumb: Style,
    /// The thumb while the pointer is on the bar or holds it.
    pub lit: Style,
    pub track: Style,
}

/// Only there when not all rows fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scrollbar {
    column: Rect,
    rows: usize,
    top: usize,
}

/// What a press on the bar took hold of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    Thumb {
        offset: usize,
        start_row: usize,
        start_top: usize,
    },
    /// Beside the thumb, which then centers on the pointer.
    Track { offset: usize },
}

struct Thumb {
    top: usize,
    height: usize,
}

impl Thumb {
    fn contains(&self, row: usize) -> bool {
        (self.top..self.top + self.height).contains(&row)
    }
}

impl Scrollbar {
    /// A bar in the last column of `area`, which shows some of `rows` from
    /// `top` on.
    pub fn new(area: Rect, rows: usize, top: usize) -> Option<Self> {
        let height = usize::from(area.height);
        (area.width > 0 && height > 1 && rows > height).then(|| Self {
            column: Rect::new(area.right() - 1, area.y, 1, area.height),
            rows,
            top: top.min(rows - height),
        })
    }

    pub fn contains(&self, at: Position) -> bool {
        self.column.contains(at)
    }

    /// The top row when the last ones show.
    pub fn last_top(&self) -> usize {
        self.rows - self.height()
    }

    pub fn grab(&self, row: u16) -> Grab {
        let row = self.track_row(row);
        let thumb = self.thumb();
        if thumb.contains(row) {
            Grab::Thumb {
                offset: row - thumb.top,
                start_row: row,
                start_top: self.top,
            }
        } else {
            Grab::Track {
                offset: thumb.height / 2,
            }
        }
    }

    /// The top row that a pointer at screen row `row` drags to.
    pub fn top_at(&self, row: u16, grab: Grab) -> usize {
        let row = self.track_row(row);
        let offset = match grab {
            Grab::Thumb {
                start_row,
                start_top,
                ..
            } if row == start_row => return start_top,
            Grab::Thumb { offset, .. } | Grab::Track { offset } => offset,
        };
        let room = self.height() - self.thumb().height;
        let thumb_top = row.saturating_sub(offset).min(room);
        rounded_ratio(thumb_top * self.last_top(), room)
    }

    /// Row `row` of the bar, for a text that is put together as lines.
    pub fn span(&self, row: usize, look: &BarLook, lit: bool) -> Span<'static> {
        if !self.thumb().contains(row) {
            return Span::styled("│", look.track);
        }
        Span::styled("█", if lit { look.lit } else { look.thumb })
    }

    pub fn draw(&self, frame: &mut Frame<'_>, look: &BarLook, lit: bool) {
        for (row, cell) in self.column.rows().enumerate() {
            frame.render_widget(self.span(row, look, lit), cell);
        }
    }

    fn height(&self) -> usize {
        usize::from(self.column.height)
    }

    fn thumb(&self) -> Thumb {
        let track = self.height();
        let height = rounded_ratio(track * track, self.rows).clamp(1, track);
        Thumb {
            top: rounded_ratio(self.top * (track - height), self.last_top()),
            height,
        }
    }

    fn track_row(&self, row: u16) -> usize {
        let last = self.column.height - 1;
        usize::from(row.saturating_sub(self.column.y).min(last))
    }
}

fn rounded_ratio(numerator: usize, denominator: usize) -> usize {
    (numerator + denominator / 2)
        .checked_div(denominator)
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "scrollbar_tests.rs"]
mod tests;
