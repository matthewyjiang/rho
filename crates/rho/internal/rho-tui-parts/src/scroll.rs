//! How far a list or a text is scrolled, by key, wheel and scrollbar.
use std::ops::Range;

use ratatui::{
    layout::{Position, Rect},
    Frame,
};

use crate::{BarLook, Grab, Scrollbar};

#[derive(Clone, Debug, Default)]
pub struct Scroll {
    top: usize,
    detached: bool,
    /// Of the last frame.
    height: usize,
    rows: usize,
    bar: Option<Scrollbar>,
    held: Option<Grab>,
}

impl Scroll {
    pub fn by(&mut self, lines: isize) {
        self.to(self.top.saturating_add_signed(lines));
    }

    pub fn page(&mut self, pages: isize) {
        self.by(pages * self.height.max(1) as isize);
    }

    fn to(&mut self, top: usize) {
        self.top = top;
        self.detached = true;
    }

    /// Keeps what `visible` is asked to reveal in view again.
    pub fn follow(&mut self) {
        self.detached = false;
    }

    /// The first row the last frame showed.
    pub(crate) fn top(&self) -> usize {
        self.top
    }

    /// How many rows the last frame showed.
    pub fn height(&self) -> usize {
        self.height
    }

    pub fn visible(
        &mut self,
        total: usize,
        height: usize,
        reveal: Option<Range<usize>>,
    ) -> Range<usize> {
        self.height = height;
        self.rows = total;
        if let Some(rows) = reveal.filter(|_| !self.detached) {
            self.top = self
                .top
                .max(rows.end.saturating_sub(height))
                .min(rows.start);
        }
        self.top = self.top.min(total.saturating_sub(height));
        self.top..total.min(self.top + height)
    }

    /// Draws the bar in the last column of `area`, which is as high as what
    /// [`Self::visible`] was asked for, and keeps it for the pointer.
    pub fn bar(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        look: &BarLook,
        pointer: Option<Position>,
    ) {
        self.bar = Scrollbar::new(area, self.rows, self.top);
        if let Some(bar) = self.bar {
            let lit = self.held.is_some() || pointer.is_some_and(|at| bar.contains(at));
            bar.draw(frame, look, lit);
        }
    }

    /// Whether the press was on the bar, which the pointer then holds.
    pub fn press(&mut self, at: Position) -> bool {
        let bar = self.bar.filter(|bar| bar.contains(at));
        self.held = bar.map(|bar| bar.grab(at.y));
        self.drag(at)
    }

    /// Whether the pointer holds the bar.
    pub fn drag(&mut self, at: Position) -> bool {
        if let (Some(bar), Some(grab)) = (self.bar, self.held) {
            self.to(bar.top_at(at.y, grab));
        }
        self.held.is_some()
    }

    /// Whether the pointer held the bar.
    pub fn release(&mut self) -> bool {
        self.held.take().is_some()
    }
}
