//! A docked pane with a header, or a bordered box. Both have an optional
//! field, a footer and a scrolling body.
use crate::{Action, BarLook, Hits, RowFill, Scroll};
use ratatui::{
    layout::{Constraint, Layout, Margin, Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

/// The colors of a [`Pane`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PaneLook {
    pub surface: Style,
    pub line: Style,
    pub bar: BarLook,
}

pub struct Pane {
    pub body: Rect,
    bar: BarLook,
    header: Rect,
    pointer: Option<Position>,
    line: Style,
    /// Cells on each side of the body that a rule covers to meet the border.
    edge: u16,
}

impl Pane {
    /// A bordered box with its title in the top border, so it has no header.
    /// The caller shortens a title that is too long for `area`.
    pub fn boxed(
        frame: &mut Frame<'_>,
        area: Rect,
        title: &str,
        look: PaneLook,
        pointer: Option<Position>,
    ) -> Self {
        frame.render_widget(Clear, area);
        let mut block = Block::bordered()
            .border_style(look.line)
            .style(look.surface);
        if !title.is_empty() {
            block = block.title(Span::styled(format!(" {title} "), look.line));
        }
        let body = block.inner(area);
        frame.render_widget(block, area);
        Self {
            body,
            bar: look.bar,
            header: Rect::default(),
            pointer,
            line: look.line,
            edge: 1,
        }
    }

    /// The same pane with `body` for its body, to draw in a part of it alone.
    pub fn at(&self, body: Rect) -> Self {
        Self { body, ..*self }
    }

    /// Takes `rows` off the top of the body, with a rule under them.
    pub fn above(&mut self, frame: &mut Frame<'_>, rows: u16) -> Rect {
        let [section, rule, body] = Layout::vertical([
            Constraint::Length(rows),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(self.body);
        self.rule(frame, rule);
        self.body = body;
        section
    }

    /// Takes `rows` off the bottom of the body, with a rule over them.
    pub fn below(&mut self, frame: &mut Frame<'_>, rows: u16) -> Rect {
        let [body, rule, section] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(rows),
        ])
        .areas(self.body);
        self.rule(frame, rule);
        self.body = body;
        section
    }

    fn rule(&self, frame: &mut Frame<'_>, row: Rect) {
        if row.is_empty() {
            return;
        }
        let ends = if self.edge > 0 {
            ("├", "┤")
        } else {
            ("", "")
        };
        let text = format!("{}{}{}", ends.0, "─".repeat(row.width.into()), ends.1);
        let row = Rect::new(
            row.x - self.edge,
            row.y,
            row.width + 2 * self.edge,
            row.height,
        );
        frame.render_widget(Span::styled(text, self.line), row);
    }

    /// Splits the body, `left` cells wide on its left, by a line that joins
    /// the rules or borders right above and below it.
    pub fn columns(&self, frame: &mut Frame<'_>, left: u16) -> [Rect; 2] {
        let [left, gap, right] = Layout::horizontal([
            Constraint::Length(left),
            Constraint::Length(3),
            Constraint::Fill(1),
        ])
        .areas(self.body);
        if gap.width < 3 || gap.height == 0 {
            return [left, right];
        }
        let x = gap.x + 1;
        let buffer = frame.buffer_mut();
        for y in gap.top()..gap.bottom() {
            buffer[(x, y)].set_symbol("│").set_style(self.line);
        }
        let joins = [(gap.y.checked_sub(1), "┬"), (Some(gap.bottom()), "┴")];
        for (y, join) in joins {
            let cell = y.and_then(|y| buffer.cell_mut(Position::new(x, y)));
            if let Some(cell) = cell.filter(|cell| cell.symbol() == "─") {
                cell.set_symbol(join);
            }
        }
        [left, right]
    }

    pub fn draw(
        frame: &mut Frame<'_>,
        area: Rect,
        look: PaneLook,
        pointer: Option<Position>,
    ) -> Self {
        frame.render_widget(Clear, area);
        let border = if frame.area() == area {
            Borders::NONE
        } else if area.right() == frame.area().right() {
            Borders::LEFT
        } else {
            Borders::RIGHT
        };
        let block = Block::new()
            .borders(border)
            .border_style(look.line)
            .style(look.surface);
        let body = block.inner(area).inner(Margin::new(1, 1));
        frame.render_widget(block, area);
        let [header, body] =
            Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(body);
        Self {
            body,
            bar: look.bar,
            pointer,
            header,
            line: look.line,
            edge: 0,
        }
    }

    pub fn header<T: Action>(
        &mut self,
        frame: &mut Frame<'_>,
        title: Span<'_>,
        button: Span<'_>,
        target: Option<(&mut Hits<T>, T)>,
    ) {
        if let Some(row) = self.action(frame, button, target) {
            frame.render_widget(title, row.inner(Margin::new(1, 0)));
        }
    }

    pub fn action<T: Action>(
        &self,
        frame: &mut Frame<'_>,
        mut button: Span<'_>,
        target: Option<(&mut Hits<T>, T)>,
    ) -> Option<Rect> {
        let row = self.header.rows().next()?;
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
        Some(Rect::new(
            self.header.x,
            row.y,
            self.header.width.saturating_sub(width + 2),
            row.height,
        ))
    }

    /// Whole tabs only. When there is too little room, keep the selected one
    /// visible and use the same rectangles for paint, hover and clicks.
    pub fn tabs<T: Action + Copy + Eq>(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        tabs: &[(T, Span<'_>)],
        selected: T,
        hits: &mut Hits<T>,
    ) {
        let Some(active) = tabs.iter().position(|(id, _)| *id == selected) else {
            return;
        };
        let mut start = active;
        let mut used = tabs[active].1.width() + 2;
        while start > 0 {
            used += tabs[start - 1].1.width() + 3;
            if used > usize::from(area.width) {
                break;
            }
            start -= 1;
        }
        let mut x = area.x;
        for (id, label) in &tabs[start..] {
            let width = label.width() + 2;
            if width > usize::from(area.right().saturating_sub(x)) {
                break;
            }
            let rect = Rect::new(x, area.y, width as u16, 1);
            let mut style = label.style;
            if self.pointer.is_some_and(|p| rect.contains(p)) && *id != selected {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            hits.push(rect, *id);
            frame.render_widget(Block::new().style(style), rect);
            frame.render_widget(label.clone().style(style), rect.inner(Margin::new(1, 0)));
            x = rect.right().saturating_add(1);
        }
    }

    pub fn field<T: Action>(
        &mut self,
        frame: &mut Frame<'_>,
        line: Line<'_>,
        caret: Option<usize>,
        target: Option<(&mut Hits<T>, T)>,
    ) {
        let [field, body] =
            Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(self.body);
        self.body = body;
        let Some(row) = field.rows().next() else {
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

    /// The scrollbar of `area`, in the margin right of it. Nothing where all
    /// rows fit.
    pub fn bar(&self, frame: &mut Frame<'_>, area: Rect, scroll: &mut Scroll) {
        let with_margin = Rect {
            width: area.width + 1,
            ..area
        };
        scroll.bar(frame, with_margin, &self.bar, self.pointer);
    }

    pub fn lines(&self, frame: &mut Frame<'_>, lines: &[Line<'_>]) {
        for (line, rect) in lines.iter().zip(self.body.rows()) {
            frame.render_widget(line, rect);
        }
    }

    pub fn row<T: Action>(
        &self,
        frame: &mut Frame<'_>,
        index: usize,
        mut line: Line<'_>,
        target: Option<(&mut Hits<T>, T, RowFill)>,
    ) {
        let Some(rect) = self.body.rows().nth(index) else {
            return;
        };
        if let Some((hits, key, hover)) = target {
            hits.push(rect, key);
            if self.pointer.is_some_and(|point| rect.contains(point)) {
                hover.recolor(&mut line);
                line = line.style(hover.style);
            }
        }
        frame.render_widget(line, rect);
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
