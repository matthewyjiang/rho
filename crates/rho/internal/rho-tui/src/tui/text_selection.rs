use std::{
    io,
    time::{Duration, Instant},
};

use ratatui::{
    layout::{Alignment, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};
use rho_tui_parts::TextSelection;
use unicode_width::UnicodeWidthStr;

use super::{clipboard::CopyOutcome, path_links::is_icon_run, theme::Theme};

const COPY_NOTICE_DURATION: Duration = Duration::from_secs(2);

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CopyNoticeTone {
    Success,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CopyNotice {
    message: String,
    tone: CopyNoticeTone,
    visible_until: Instant,
}

impl CopyNotice {
    pub(super) fn from_copy_result(
        result: io::Result<CopyOutcome>,
        character_count: usize,
        now: Instant,
    ) -> Self {
        match result {
            Ok(CopyOutcome::Confirmed) => {
                Self::count_message(character_count, "copied", CopyNoticeTone::Success, now)
            }
            Ok(CopyOutcome::SentToTerminal) => Self::count_message(
                character_count,
                "sent to terminal",
                CopyNoticeTone::Warning,
                now,
            ),
            Err(error) => Self {
                message: format!("copy failed: {error}"),
                tone: CopyNoticeTone::Error,
                visible_until: now + COPY_NOTICE_DURATION,
            },
        }
    }

    fn count_message(
        character_count: usize,
        suffix: &str,
        tone: CopyNoticeTone,
        now: Instant,
    ) -> Self {
        let unit = if character_count == 1 {
            "char"
        } else {
            "chars"
        };
        Self {
            message: format!("{character_count} {unit} {suffix}"),
            tone,
            visible_until: now + COPY_NOTICE_DURATION,
        }
    }

    pub(super) fn visible_until(&self) -> Instant {
        self.visible_until
    }

    pub(super) fn is_visible(&self, now: Instant) -> bool {
        now < self.visible_until
    }
}

pub(super) fn render_copy_notice(
    frame: &mut Frame<'_>,
    area: Rect,
    notice: &CopyNotice,
    now: Instant,
) {
    if !notice.is_visible(now) || area.width == 0 || area.height == 0 {
        return;
    }

    let popup_width = UnicodeWidthStr::width(notice.message.as_str())
        .saturating_add(4)
        .min(area.width as usize) as u16;
    let popup_height = area.height.min(3);
    let popup = Rect::new(
        area.x
            .saturating_add(area.width.saturating_sub(popup_width)),
        area.y,
        popup_width,
        popup_height,
    );
    let style = match notice.tone {
        CopyNoticeTone::Success => Theme::success(),
        CopyNoticeTone::Warning => Theme::warning(),
        CopyNoticeTone::Error => Theme::error(),
    };

    frame.render_widget(Clear, popup);
    let base = Theme::surface();
    if popup.width >= 3 && popup.height >= 3 {
        frame.render_widget(
            Paragraph::new(notice.message.as_str())
                .alignment(Alignment::Center)
                .style(base.patch(style))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(style)
                        .style(base),
                ),
            popup,
        );
    } else {
        frame.render_widget(
            Paragraph::new(notice.message.as_str())
                .alignment(Alignment::Right)
                .style(base.patch(style)),
            popup,
        );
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
