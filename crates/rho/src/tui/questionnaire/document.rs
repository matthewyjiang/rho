//! Markdown a form shows above its questions, such as the plan it asks to
//! approve. It scrolls by itself, so the choices stay on screen under it.

use std::cell::RefCell;

use ratatui::text::Line;

use crate::tui::{
    divider::{labeled_divider_line, DividerCaption},
    markdown::{push_wrapped_markdown_without_copy_button, CodeFenceState, StreamLineStart},
    request_focus::RequestKeys,
    syntax::syntax_set_ready,
    theme::Theme,
};

/// Rows a document keeps on the shortest screen.
const MIN_PAGE_ROWS: usize = 3;

/// How far to scroll a document; up is negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum DocumentScroll {
    Pages(isize),
    Rows(isize),
}

#[derive(Debug)]
pub(super) struct FormDocument {
    markdown: String,
    /// The first row on screen.
    top: usize,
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
    page: usize,
}

impl FormDocument {
    pub(super) fn new(markdown: String) -> Self {
        Self {
            markdown,
            top: 0,
            shown: RefCell::default(),
        }
    }

    pub(super) fn scroll(&mut self, scroll: DocumentScroll) {
        let shown = self.shown.get_mut();
        let last_top = shown.rows.len().saturating_sub(shown.page);
        let rows = match scroll {
            DocumentScroll::Pages(pages) => pages.saturating_mul(shown.page as isize),
            DocumentScroll::Rows(rows) => rows,
        };
        self.top = self
            .top
            .min(last_top)
            .saturating_add_signed(rows)
            .min(last_top);
    }

    /// At most `height` rows, the rule under them included, which says what
    /// part of a longer document shows.
    pub(super) fn frame(
        &self,
        width: usize,
        height: usize,
        keys: RequestKeys,
    ) -> Vec<Line<'static>> {
        let mut shown = self.shown.borrow_mut();
        shown.render(&self.markdown, width);
        let page = height.saturating_sub(1).max(MIN_PAGE_ROWS);
        shown.page = page;
        let total = shown.rows.len();
        let top = self.top.min(total.saturating_sub(page));
        let end = (top + page).min(total);
        let mut lines = shown.rows[top..end].to_vec();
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
            page: self.page,
        };
    }
}
