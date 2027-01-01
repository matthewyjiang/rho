//! A pane with a title, an action, a field, and a scrolling body.
use crate::Hits;
use ratatui::{
    layout::{Constraint, Layout, Margin, Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

pub struct Pane {
    pub body: Rect,
    header: Rect,
    field: Rect,
    pointer: Option<Position>,
}

impl Pane {
    pub fn draw(
        frame: &mut Frame<'_>,
        area: Rect,
        surface: Style,
        divider: Style,
        pointer: Option<Position>,
    ) -> Self {
        frame.render_widget(Clear, area);
        let border = if frame.area() == area {
            Borders::NONE
        } else {
            Borders::RIGHT
        };
        let block = Block::new()
            .borders(border)
            .border_style(divider)
            .style(surface);
        let body = block.inner(area).inner(Margin::new(1, 1));
        frame.render_widget(block, area);
        let [header, field, body] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(2),
            Constraint::Fill(1),
        ])
        .areas(body);
        Self {
            body,
            pointer,
            header,
            field,
        }
    }

    pub fn header<T>(
        &mut self,
        frame: &mut Frame<'_>,
        title: Span<'_>,
        mut button: Span<'_>,
        target: Option<(&mut Hits<T>, T)>,
    ) {
        let Some(row) = self.header.rows().next() else {
            return;
        };
        let row = row.inner(Margin::new(1, 0));
        let width = button.width().min(usize::from(row.width)) as u16;
        let action = Rect::new(row.right() - width, row.y, width, row.height);
        if let Some((hits, key)) = target {
            hits.push(action, key);
            if self.pointer.is_some_and(|p| action.contains(p)) {
                button.style = button.style.add_modifier(Modifier::UNDERLINED);
            }
        }
        frame.render_widget(button, action);
        frame.render_widget(
            title,
            Rect {
                width: row.width.saturating_sub(width + 1),
                ..row
            },
        );
    }

    pub fn field<T>(
        &mut self,
        frame: &mut Frame<'_>,
        line: Line<'_>,
        caret: Option<usize>,
        target: Option<(&mut Hits<T>, T)>,
    ) {
        let Some(row) = self.field.rows().next() else {
            return;
        };
        if let Some((hits, key)) = target {
            hits.push(row, key);
        }
        frame.render_widget(line, row);
        if let Some(x) = caret.filter(|&x| x < usize::from(row.width)) {
            frame.set_cursor_position(Position::new(row.x + x as u16, row.y));
        }
    }

    pub fn empty(&self, frame: &mut Frame<'_>, label: Line<'_>) {
        frame.render_widget(label, self.body);
    }

    pub fn footer(&mut self, frame: &mut Frame<'_>, lines: Vec<Line<'_>>) {
        let height = lines.len().min(usize::from(self.body.height / 2)) as u16;
        self.body.height -= height;
        frame.render_widget(
            Paragraph::new(lines),
            Rect::new(self.body.x, self.body.bottom(), self.body.width, height),
        );
    }
}
