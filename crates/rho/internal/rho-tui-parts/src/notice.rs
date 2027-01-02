//! Short messages in a corner, over whatever is there.
use std::borrow::Cow;

use ratatui::{
    layout::{Alignment, Constraint, Layout, Rect},
    style::Style,
    text::Line,
    widgets::{Block, Clear, Paragraph},
    Frame,
};

pub struct Notice<'a> {
    pub text: Cow<'a, str>,
    pub style: Style,
    /// In a box of three rows, where there is room for one.
    pub boxed: bool,
}

/// Draws `notices` from the top right corner of `area` down.
pub fn draw_notices(frame: &mut Frame<'_>, area: Rect, surface: Style, notices: &[Notice<'_>]) {
    let mut left = area;
    for notice in notices {
        let text = match notice.boxed {
            true => notice.text.to_string(),
            false => format!(" {} ", notice.text),
        };
        let (height, border) = if notice.boxed { (3, 4) } else { (1, 0) };
        let width = u16::try_from(Line::raw(&text).width() + border).unwrap_or(u16::MAX);
        let [row, below] =
            Layout::vertical([Constraint::Max(height), Constraint::Fill(1)]).areas(left);
        left = below;
        let [_, rect] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Max(width)]).areas(row);
        frame.render_widget(Clear, rect);
        let text = Paragraph::new(text).style(surface.patch(notice.style));
        let text = if notice.boxed && rect.width >= 3 && rect.height >= 3 {
            let block = Block::bordered().border_style(notice.style).style(surface);
            text.alignment(Alignment::Center).block(block)
        } else {
            text.alignment(Alignment::Right)
        };
        frame.render_widget(text, rect);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{backend::TestBackend, Terminal};

    use super::*;

    #[test]
    fn notices_stack_from_the_top_right_corner() {
        for (height, expected) in [
            (
                4,
                vec![
                    "  ┌────────┐",
                    "  │ copied │",
                    "  └────────┘",
                    "      saved ",
                ],
            ),
            // No room for the box, nor for what would come after it.
            (1, vec!["      copied"]),
        ] {
            let mut terminal = Terminal::new(TestBackend::new(12, height)).unwrap();
            let notice = |text, boxed| Notice {
                text: Cow::Borrowed(text),
                style: Style::new(),
                boxed,
            };
            terminal
                .draw(|frame| {
                    let notices = [notice("copied", true), notice("saved", false)];
                    draw_notices(frame, frame.area(), Style::new(), &notices);
                })
                .unwrap();
            let expected = expected.iter().map(|row| &row[..]);
            let shown = terminal.backend().buffer();
            let rows: Vec<String> = shown
                .area
                .rows()
                .map(|row| row.positions().map(|at| shown[at].symbol()).collect())
                .collect();
            assert!(rows.iter().map(String::as_str).eq(expected), "{rows:?}");
        }
    }
}
