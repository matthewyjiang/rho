use ratatui::text::{Line, Span};
use rho_tui_parts::TextSelection;

use super::{path_links::is_icon_run, theme::Theme};

impl super::App {
    /// The history cache and live tail both number their decorations locally.
    pub(super) fn selected_history_text(
        &mut self,
        selection: TextSelection,
        lines: &[Line<'_>],
        width: usize,
        live: &super::conversation::LiveHistory,
    ) -> Option<String> {
        let header = self.visible_session_header_len(width);
        let cache = self.chat.lines();
        let tail = header + cache.total_lines();
        let first = selection.selected_line_range().start;
        let has_row = |row| {
            if row >= tail {
                !live.decoration_rows.contains(&(row - tail))
            } else {
                row < header || !cache.is_decoration(row - header)
            }
        };
        selection.selected_text_where(lines, first, has_row, is_text)
    }
}

/// The COPY button of a code block and the icons of paths are none.
pub(super) fn is_text(span: &Span<'_>) -> bool {
    !is_code_block_copy_span(span) && !is_icon_run(&span.content)
}

pub(super) fn is_code_block_copy_span(span: &Span<'_>) -> bool {
    matches!(span.content.as_ref(), " COPY " | "COPY")
        && span.style == Theme::markdown_code_copy_button(/*hovered*/ false)
}

#[cfg(test)]
#[path = "text_selection_tests.rs"]
mod tests;
