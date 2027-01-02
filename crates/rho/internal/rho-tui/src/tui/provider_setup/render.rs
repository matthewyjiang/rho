//! Draws the form: one row per field, its help below it, and the keys.
use super::form::Form;
use crate::tui::{
    composer_pointer::{ComposerChoice, ComposerHit},
    display_width,
    line_editor_view::{EditorPresentation, EditorViewport},
    panel_text::indented_wrapped_lines,
    view_composer::ComposerFrame,
    InlineChoice, Theme,
};
use ratatui::{
    layout::Position,
    style::Style,
    text::{Line, Span},
};
use rho_protocol::SetupInput;

impl Form {
    fn help(&self, id: &str) -> Option<(&str, Style)> {
        if let Some((field, message)) = &self.error {
            if field.as_deref().unwrap_or("save") == id {
                return Some((message, Theme::error()));
            }
        }
        if id == "model" {
            return self
                .manual
                .as_ref()
                .map(|(_, reason)| (reason.as_str(), Theme::dim()));
        }
        let field = self.field(id)?;
        if let SetupInput::Key(key) = &field.input {
            if self.removable() {
                if self.moved() {
                    return Some(("Address changed: saved key won't be sent. Leave blank to remove it, or enter a new key.", Theme::warning()));
                }
                if self.clear && self.secret.value.is_empty() {
                    return Some(("Saved key will be removed on save.", Theme::warning()));
                }
            }
            if field.required && field.help.is_none() {
                return Some((&key.obtain, Theme::dim()));
            }
        }
        field.help.as_deref().map(|text| (text, Theme::dim()))
    }

    pub(in crate::tui) fn frame(
        &self,
        choice: &InlineChoice,
        width: usize,
        room: usize,
    ) -> ComposerFrame {
        if width == 0 || room == 0 {
            return ComposerFrame::new(Vec::new(), Position::default());
        }
        // Values line up after two marker cells, the longest label and a gap.
        let label_width = self
            .method
            .fields
            .iter()
            .map(|field| display_width(&field.label))
            .fold(10, usize::max)
            + 2;
        let column = (2 + label_width).min(width.saturating_sub(1));
        let compact = width <= 44
            && (self.error.is_some() || (self.method.fields.len() >= 3 && !self.method.edit));
        let mut lines = vec![Line::styled(choice.title.clone(), Theme::text_strong())];
        if let Some(help) = self
            .method
            .help
            .as_deref()
            .filter(|_| self.manual.is_none())
        {
            lines.extend(indented_wrapped_lines(
                help,
                /*indent*/ 2,
                width,
                Theme::dim(),
            ));
        }
        let mut caret = Position::default();
        let mut window = None;
        let mut targets = Vec::new();
        let mut focused = 0..0;
        for (index, row) in choice.options.iter().enumerate() {
            let id = row.value.as_str();
            let active = choice.selected_value() == id;
            if !compact && (index == 0 || id == "save") {
                lines.push(Line::default());
            }
            let start = lines.len();
            // Clearing belongs to the key above it, so it stands with its value.
            let indent = if id == "clear" {
                column.saturating_sub(2)
            } else {
                0
            };
            let mut line = Line::from(vec![
                Span::raw(" ".repeat(indent)),
                Span::styled(if active { "→ " } else { "  " }, Theme::input_prompt()),
            ]);
            let style = if active {
                Theme::accent()
            } else {
                Theme::text()
            };
            if matches!(id, "save" | "clear") {
                line.push_span(Span::styled(row.label.clone(), style));
            } else {
                line.push_span(Span::styled(
                    format!("{:<label_width$}", row.label),
                    if active { style } else { Theme::dim() },
                ));
                let (value, edited) = self.value(id, style, width.saturating_sub(column));
                line.push_span(value);
                if let Some(view) = edited.filter(|_| active) {
                    caret.x = (column + view.cursor_column) as u16;
                    window = Some(view.window);
                }
            }
            lines.push(line);
            if let Some((help, style)) = self.help(id) {
                let mut detail = indented_wrapped_lines(help, column, width, style);
                if width == 44 && detail.len() > 3 {
                    detail = indented_wrapped_lines(help, /*indent*/ 2, width, style);
                }
                lines.extend(detail);
            }
            if active {
                caret.y = start as u16;
                focused = start..lines.len();
            }
            targets.push(
                ComposerHit::rows(start..lines.len(), ComposerChoice::InlineChoice(index))
                    .with_active(active),
            );
        }
        // Without room for all, the title and the keys stay, and the focused
        // row with its help scrolls into what is left between them.
        let between = room.saturating_sub(2);
        let skip = focused
            .end
            .saturating_sub(1 + between)
            .min(focused.start.saturating_sub(1));
        if skip > 0 {
            lines.drain(1..=skip);
            caret.y -= skip as u16;
            targets.retain_mut(|hit| {
                hit.lines =
                    hit.lines.start.saturating_sub(skip)..hit.lines.end.saturating_sub(skip);
                hit.lines.end > 1
            });
        }
        lines.truncate(room.saturating_sub(1));
        if lines.len() + 2 <= room {
            lines.push(Line::default());
        }
        lines.push(Line::styled(
            if self.parent.is_some() {
                "  ↑↓ move · Enter choose · Esc back"
            } else {
                "  ↑↓ move · Enter choose · Esc cancel"
            },
            Theme::dim(),
        ));
        ComposerFrame {
            choice_hits: targets,
            editor_window: window,
            ..ComposerFrame::new(lines, caret)
        }
    }

    /// What field `id` shows in `width` cells, with its editor's view when it
    /// has one.
    fn value(
        &self,
        id: &str,
        style: Style,
        width: usize,
    ) -> (Span<'static>, Option<EditorViewport>) {
        if self.secret_field(id) {
            let view = self.secret.viewport(EditorPresentation::Masked, width);
            let value = if !view.value.is_empty() {
                Span::styled(view.value.clone(), Theme::text())
            } else if self.retained() {
                Span::styled("Saved key", Theme::dim_italic())
            } else if self.edits_text(id) && self.field(id).is_some_and(|field| !field.required) {
                Span::styled("Optional", Theme::dim_italic())
            } else {
                Span::default()
            };
            return (value, Some(view));
        }
        let editor = match &self.manual {
            Some((editor, _)) => editor,
            None => &self.editors[id],
        };
        if let Some(SetupInput::Choice { options, .. }) = self.field(id).map(|field| &field.input) {
            let chosen = options.iter().find(|option| option.value == editor.value);
            let label = chosen.map(|option| option.label.clone());
            return (Span::styled(label.unwrap_or_default(), style), None);
        }
        let view = editor.viewport(EditorPresentation::VisibleControls, width);
        (Span::styled(view.value.clone(), style), Some(view))
    }
}
