//! A checklist only wraps again when its content or its width changes.
use super::{
    panel_text::indented_wrapped_lines,
    render::wrap_text_lines,
    right_dock::{Dock, Tab},
    App, Theme,
};
use ratatui::{
    style::Modifier,
    text::{Line, Span},
    Frame,
};
use rho_sessions::tools::todo::{TodoList, TodoStatus};
use rho_tui_parts::{Pane, Scroll};

#[derive(Default)]
pub(super) struct TodoView {
    width: usize,
    lines: Vec<Line<'static>>,
    pub(super) scroll: Scroll,
}

impl TodoView {
    pub(super) fn draw(&mut self, frame: &mut Frame<'_>, pane: &Pane, list: Option<&TodoList>) {
        let width = usize::from(pane.body.width);
        let height = usize::from(pane.body.height);
        if width != self.width {
            let (lines, current) = Self::rows(list, width);
            self.width = width;
            self.lines = lines;
            if let Some(row) = current {
                self.scroll.follow();
                self.scroll
                    .visible(self.lines.len(), height, Some(row..row + 1));
            }
        }
        let visible = self.scroll.visible(self.lines.len(), height, None);
        pane.lines(frame, &self.lines[visible]);
    }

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
        self.toggle_right(Tab::Todo);
        Ok(())
    }

    pub(super) fn set_todo_list(&mut self, list: Option<TodoList>) -> bool {
        if self.todo_list == list {
            return false;
        }
        self.todo_list = list;
        if let Some(Dock::Todo(view)) = self.window.right_mut() {
            view.width = 0;
            return true;
        }
        false
    }
}
