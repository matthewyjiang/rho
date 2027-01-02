//! Project public controls before layout and paint the opaque editor afterward.
use super::form::Form;
use crate::tui::{
    composer_pointer::{ComposerChoice, ComposerHit},
    line_editor_view::EditorPresentation,
    panel_text::indented_wrapped_lines,
    view_composer::ComposerFrame,
    InlineChoice, Theme,
};
use ratatui::{
    layout::Position,
    style::Style,
    text::{Line, Span},
};
use rho_protocol::{SetupInput, SetupKey};
use rho_tui_parts::{Choice, Field, Hits, List, TextField};

impl Form {
    fn help(&self, id: &str) -> Option<(&str, Style)> {
        if let Some((field, message)) = &self.error {
            if field.as_deref().unwrap_or("save") == id {
                return Some((message, Theme::error()));
            }
        }
        if id == "model" {
            return Some((
                "Rho can't list models here or check whether this name is right.",
                Theme::dim(),
            ));
        }
        let field = self.field(id)?;
        if matches!(field.input, SetupInput::Address { .. })
            && self.method.target.saved.contains_key(id)
        {
            return None;
        }
        if let SetupInput::Key { obtain, .. } = &field.input {
            if self.method.target.key == SetupKey::Stored && !self.endpoint_bound() {
                if self.moved() {
                    return Some(("New host or port: saved key won't be sent. Leave blank to remove it, or enter a new key.", Theme::warning()));
                }
                if self.clear && self.secret.value.is_empty() {
                    return Some(("Saved key will be removed on save.", Theme::warning()));
                }
            }
            if field.required && field.help.is_none() {
                return Some((obtain, Theme::dim()));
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
        let label_width = self.layout.label_width;
        let column = (2 + label_width).min(width.saturating_sub(1));
        let mut caret = Position::default();
        let mut window = None;
        let fields = choice
            .options
            .iter()
            .map(|row| {
                let target = row.value.clone();
                let active = choice.selected_value() == target;
                let mut label = Line::from(Span::styled(
                    if active { "→ " } else { "  " },
                    Theme::input_prompt(),
                ));
                let style = if active {
                    Theme::accent()
                } else {
                    Theme::text()
                };
                if matches!(target.as_str(), "save" | "clear") {
                    return Field::Text(TextField {
                        target,
                        label,
                        value: Span::styled(row.label.clone(), style),
                    });
                }
                label.push_span(Span::styled(
                    format!("{:<label_width$}", row.label),
                    if active { style } else { Theme::dim() },
                ));
                if self.secret_field(&target) {
                    return Field::Secret { target, label };
                }
                let editor = if target == "model" {
                    self.manual.as_ref().unwrap()
                } else {
                    &self.editors[&target]
                };
                if let Some(SetupInput::Choice { options, .. }) =
                    self.field(&target).map(|f| &f.input)
                {
                    let selected = options
                        .iter()
                        .find(|o| o.value == editor.value)
                        .map(|o| o.label.clone())
                        .unwrap_or_default();
                    return Field::Choice(Choice {
                        target,
                        label,
                        selection: Span::styled(selected, style),
                    });
                }
                let view = editor.viewport(
                    EditorPresentation::VisibleControls,
                    width.saturating_sub(column),
                );
                if active {
                    caret.x = (column + view.cursor_column) as u16;
                    window = Some(view.window);
                }
                Field::Text(TextField {
                    target,
                    label,
                    value: Span::styled(view.value, style),
                })
            })
            .collect::<Vec<_>>();
        let compact = width <= 44
            && (self.error.is_some()
                || (self.method.fields.len() >= 3
                    && !self.method.target.saved.contains_key("api")));
        let mut lines = vec![Line::styled(choice.title.clone(), Theme::text_strong())];
        if self.method.fields.is_empty() && self.manual.is_none() {
            lines.extend(indented_wrapped_lines(
                &self.method.label,
                /*indent*/ 2,
                width,
                Theme::dim(),
            ));
        }
        let mut hits = Hits::default();
        let mut list = List::default();
        let mut targets = Vec::new();
        let mut selected = None;
        for part in fields {
            let start = lines.len();
            let slot = part.place(width as u16, &mut lines, &mut hits);
            let id = hits
                .at(Position::new(0, start as u16))
                .expect("placed control");
            let index = choice.options.iter().position(|o| &o.value == id).unwrap();
            let active = choice.selected_value() == id;
            if let Some(slot) = slot {
                let view = self
                    .secret
                    .viewport(EditorPresentation::Masked, slot.area.width as usize);
                if active {
                    caret.x = slot.area.x + view.cursor_column as u16;
                    window = Some(view.window);
                }
                let value = if !view.value.is_empty() {
                    Span::styled(view.value, Theme::text())
                } else if self.retained() {
                    Span::styled("Saved key", Theme::dim_italic())
                } else if self.field(id).is_some_and(|f| !f.required)
                    && self.method.target.key != SetupKey::Environment
                {
                    Span::styled("Optional", Theme::dim_italic())
                } else {
                    Span::default()
                };
                lines[start].push_span(value);
            }
            if let Some((help, style)) = self.help(id) {
                let mut detail = indented_wrapped_lines(help, column, width, style);
                if width == 44 && detail.len() > 3 {
                    detail = indented_wrapped_lines(help, /*indent*/ 2, width, style);
                }
                lines.extend(detail);
            }
            let gap = usize::from(!compact && (start == 1 || id == "save"));
            if gap > 0 {
                lines.insert(start, Line::default());
            }
            let count = lines.len() - start - gap;
            if active {
                selected = Some(targets.len());
                caret.y = (start + gap) as u16;
            }
            list.measure(gap, count);
            targets.push(
                ComposerHit::rows(
                    start + gap..lines.len(),
                    ComposerChoice::InlineChoice(index),
                )
                .with_active(active),
            );
        }
        let viewport = list.field_viewport(width as u16, room.saturating_sub(2) as u16, selected);
        if lines.len() + 1 > room && !viewport.items.is_empty() {
            let first = list.start(viewport.items.start);
            let skip = first.min(lines.len() + 1 - room);
            if skip > 0 {
                lines.drain(1..=skip);
                caret.y = caret.y.saturating_sub(skip as u16);
                targets.retain_mut(|hit| {
                    hit.lines =
                        hit.lines.start.saturating_sub(skip)..hit.lines.end.saturating_sub(skip);
                    hit.lines.end > 1
                });
            }
            lines.truncate(room.saturating_sub(1));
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
}
