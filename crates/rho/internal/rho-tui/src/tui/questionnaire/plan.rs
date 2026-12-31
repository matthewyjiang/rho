//! The plan a plan approval shows above its choices, as markdown. It scrolls
//! by itself, so the choices stay on screen under it.

use std::cell::{Cell, RefCell};

use ratatui::text::Line;

use crate::tui::{
    divider::{labeled_divider_line, DividerCaption},
    markdown::{push_wrapped_markdown_without_copy_button, CodeFenceState, StreamLineStart},
    request_focus::RequestKeys,
    syntax::syntax_set_ready,
    theme::Theme,
};

/// Rows of a plan that show on the shortest screen.
const MIN_PAGE_ROWS: usize = 3;

/// How far to scroll the preview; up is negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum QuestionScroll {
    Pages(isize),
    Rows(isize),
}

#[derive(Debug)]
pub(super) struct PlanView {
    markdown: String,
    preview: Preview,
    /// What the last frame showed, which scrolling is measured by. Frames
    /// are built from a shared borrow, and rendering markdown for each would
    /// highlight its code again.
    shown: RefCell<Shown>,
}

#[derive(Debug, Default)]
struct Shown {
    width: usize,
    theme_generation: u64,
    syntax_ready: bool,
    rows: Vec<Line<'static>>,
}

impl PlanView {
    pub(super) fn new(markdown: String) -> Self {
        Self {
            markdown,
            preview: Preview::default(),
            shown: RefCell::default(),
        }
    }

    /// Returns false when the whole plan is on screen.
    pub(super) fn scroll(&mut self, scroll: QuestionScroll) -> bool {
        self.preview.scroll(scroll)
    }

    /// At most `height` rows, the rule under them included, which says what
    /// part of a longer plan shows.
    pub(super) fn frame(
        &self,
        width: usize,
        height: usize,
        keys: RequestKeys,
    ) -> Vec<Line<'static>> {
        let mut shown = self.shown.borrow_mut();
        shown.render(&self.markdown, width);
        let page = height.saturating_sub(1).max(MIN_PAGE_ROWS);
        self.preview.frame(&shown.rows, page, width, keys)
    }
}

/// Plain prompts and markdown plans page by rendered rows, not source lines.
#[derive(Debug, Default)]
pub(super) struct Preview {
    top: usize,
    /// Page length and last valid starting row from the last shared-borrow render.
    bounds: Cell<(usize, usize)>,
}

impl Preview {
    pub(super) fn scroll(&mut self, scroll: QuestionScroll) -> bool {
        let (page, last_top) = self.bounds.get();
        let rows = match scroll {
            QuestionScroll::Pages(pages) => pages.saturating_mul(page as isize),
            QuestionScroll::Rows(rows) => rows,
        };
        self.top = self
            .top
            .min(last_top)
            .saturating_add_signed(rows)
            .min(last_top);
        last_top > 0
    }

    pub(super) fn clear(&self) {
        self.bounds.set((0, 0));
    }

    pub(super) fn start(&self, total: usize, page: usize) -> usize {
        self.top.min(total.saturating_sub(page))
    }

    pub(super) fn frame(
        &self,
        rows: &[Line<'static>],
        page: usize,
        width: usize,
        keys: RequestKeys,
    ) -> Vec<Line<'static>> {
        let total = rows.len();
        let last_top = total.saturating_sub(page);
        self.bounds.set((page, last_top));
        let top = self.start(total, page);
        let end = (top + page).min(total);
        let mut lines = rows[top..end].to_vec();
        let position = (total > page).then(|| format!("{}-{end} of {total}", top + 1));
        let caption = position.map(|position| {
            let hint = keys.hints(format!("PgUp/PgDn · {position}"));
            [hint, position]
        });
        lines.push(labeled_divider_line(
            /*left*/ None,
            DividerCaption::new(caption.into_iter().flatten(), Theme::dim()),
            Theme::dim(),
            width,
        ));
        lines
    }
}

impl Shown {
    fn render(&mut self, markdown: &str, width: usize) {
        let theme_generation = Theme::generation();
        let syntax_ready = syntax_set_ready();
        if !self.rows.is_empty()
            && self.width == width
            && self.theme_generation == theme_generation
            && self.syntax_ready == syntax_ready
        {
            return;
        }
        let mut rows = Vec::new();
        push_wrapped_markdown_without_copy_button(
            &mut rows,
            markdown.trim(),
            width,
            &mut CodeFenceState::default(),
            StreamLineStart::Fresh,
        );
        *self = Self {
            width,
            theme_generation,
            syntax_ready,
            rows,
        };
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
