//! How much of a request's text the screen has shown.

use std::ops::Range;

/// The lines of the text that a frame has, below its title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) struct Page {
    /// The columns the text is wrapped to.
    pub(super) width: usize,
    pub(super) first: usize,
    pub(super) past_last: usize,
    /// How many lines the whole text has.
    pub(super) of: usize,
}

/// How far the text was on the screen, from its first line on without a gap.
#[derive(Debug, Default)]
pub(super) struct Seen {
    /// The first line not seen yet at this width. Another width breaks the
    /// lines elsewhere, so there it starts again.
    until: usize,
    width: usize,
    all: bool,
}

impl Seen {
    /// Rows `shown` of the frame that has `page` were painted.
    pub(super) fn painted(&mut self, page: Page, shown: Range<usize>) {
        if shown.start > 1 || shown.end < 1 + page.past_last - page.first {
            return;
        }
        self.until = self.reaches(page);
        self.width = page.width;
        self.all |= self.until == page.of;
    }

    pub(super) fn all(&self) -> bool {
        self.all
    }

    /// Whether all of it is seen once `page` is painted.
    pub(super) fn all_with(&self, page: Page) -> bool {
        self.all || self.reaches(page) == page.of
    }

    /// The first line not seen yet at `width`.
    pub(super) fn until(&self, width: usize) -> usize {
        if self.width == width {
            self.until
        } else {
            0
        }
    }

    /// [`Self::until`] once `page` is painted.
    fn reaches(&self, page: Page) -> usize {
        let until = self.until(page.width);
        if page.first <= until {
            until.max(page.past_last)
        } else {
            until
        }
    }
}
