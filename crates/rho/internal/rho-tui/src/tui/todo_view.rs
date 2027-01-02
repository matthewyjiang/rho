//! A checklist only wraps again when its content or its width changes.
use super::{
    panel_text::indented_wrapped_lines,
    panels::{docked, Kind, Offered, Paint, Panel, Row, Section, Then, View},
    render::wrap_text_lines,
    window::Side,
    App, Theme,
};
use crossterm::event::KeyCode;
use ratatui::{
    layout::Position,
    style::Modifier,
    text::{Line, Span},
    Frame,
};
use rho_sessions::tools::todo::{TodoList, TodoStatus};
use rho_tui_parts::{Pane, Scroll, Text};
use std::{borrow::Cow, sync::LazyLock};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Do {
    Scroll(isize),
    Page(isize),
}

static SECTIONS: LazyLock<Vec<Section<Do>>> = LazyLock::new(|| {
    use Do::*;
    use KeyCode::*;
    vec![Section::new(
        "Todo",
        [
            Row::new(
                [
                    (Up, Scroll(-1)),
                    (Down, Scroll(1)),
                    (Char('j'), Scroll(1)),
                    (Char('k'), Scroll(-1)),
                ],
                "Scroll",
            ),
            Row::new([(PageUp, Page(-1)), (PageDown, Page(1))], "Scroll a page"),
            Row::new(
                [(Home, Scroll(isize::MIN)), (End, Scroll(isize::MAX))],
                "Top or bottom",
            ),
        ],
    )]
});

const NAME: &str = "Todo";

pub(super) const KIND: Kind = Kind {
    name: Cow::Borrowed(NAME),
    side: Side::Right,
    open: |app| {
        docked(TodoView {
            list: app.todo_list.clone(),
            ..TodoView::default()
        })
    },
};

#[derive(Default)]
pub(super) struct TodoView {
    list: Option<TodoList>,
    text: Text,
    /// The task in progress was brought into view.
    revealed: bool,
}

impl View for TodoView {
    fn scroll(&mut self, _at: Position) -> &mut Scroll {
        &mut self.text.scroll
    }

    fn text_at(&mut self, _at: Position) -> Option<&mut Text> {
        Some(&mut self.text)
    }
}

impl Panel for TodoView {
    type Action = Do;
    type Row = ();

    fn sections(&self) -> &[Section<Do>] {
        &SECTIONS
    }

    fn offers(&self, _action: Do) -> bool {
        true
    }

    fn act(&mut self, action: Offered<Do>) -> Then {
        match action.action() {
            Do::Scroll(by) => self.text.scroll.by(by),
            Do::Page(pages) => self.text.scroll.page(pages),
        }
        None
    }

    fn draw(&mut self, frame: &mut Frame<'_>, pane: &mut Pane, _paint: Paint<'_, Self>) {
        let width = usize::from(pane.body.width);
        let mut current = None;
        self.text.wrap(width, Theme::generation(), |width| {
            let (lines, row) = Self::rows(self.list.as_ref(), width);
            current = row;
            lines
        });
        let reveal = current.filter(|_| !std::mem::replace(&mut self.revealed, true));
        self.text.draw(frame, pane, reveal.map(|row| row..row + 1));
    }
}

impl TodoView {
    /// Return the wrapped rows and the first in-progress item's first row for initial focus.
    fn rows(list: Option<&TodoList>, width: usize) -> (Vec<Line<'static>>, Option<usize>) {
        let Some(list) = list.filter(|list| !list.todos.is_empty()) else {
            return (
                indented_wrapped_lines("No tasks in this session", 1, width, Theme::dim()),
                None,
            );
        };
        let done = list
            .todos
            .iter()
            .filter(|item| item.status == TodoStatus::Completed)
            .count();
        let summary = format!("{done} of {} done", list.todos.len());
        let mut lines = indented_wrapped_lines(&summary, 1, width, Theme::dim());
        lines.push(Line::default());
        let mut current_row = None;
        for item in &list.todos {
            let (marker, style) = match item.status {
                TodoStatus::Completed => ("✓", Theme::dim()),
                TodoStatus::InProgress => {
                    current_row.get_or_insert(lines.len());
                    ("▸", Theme::accent().add_modifier(Modifier::BOLD))
                }
                TodoStatus::Pending => ("○", Theme::text()),
            };
            // Continuation rows align under the item text, not its status marker.
            let prefix = format!(" {marker} ");
            let indent = super::display_width(&prefix).min(width.saturating_sub(1));
            for (index, mut line) in
                wrap_text_lines(&item.content, width.saturating_sub(indent).max(1), style)
                    .into_iter()
                    .enumerate()
            {
                let lead = if index == 0 {
                    super::render::truncate_one_line(&prefix, indent)
                } else {
                    " ".repeat(indent)
                };
                line.spans.insert(0, Span::styled(lead, style));
                lines.push(line);
            }
        }
        (lines, current_row)
    }
}

impl App {
    pub(super) fn execute_todo_command(&mut self) -> anyhow::Result<()> {
        self.toggle_panel(NAME);
        Ok(())
    }

    pub(super) fn set_todo_list(&mut self, list: Option<TodoList>) -> bool {
        if self.todo_list == list {
            return false;
        }
        self.todo_list = list;
        if let Some(view) = self.window.docked_mut::<TodoView>() {
            view.list.clone_from(&self.todo_list);
            view.text.changed();
            return true;
        }
        false
    }
}
