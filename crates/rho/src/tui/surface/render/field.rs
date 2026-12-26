//! Wrap editable values without losing whitespace or changing character indices.
use super::{ink, wrapped, FieldKind, Painter};
use crate::tui::render::{display_width, wrap_line_at_whitespace_ranges};
use crate::tui::{render::spans_display_width, theme::Theme};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_segmentation::UnicodeSegmentation;

impl Painter<'_> {
    pub(super) fn value(
        &self,
        focus: Option<usize>,
        value: &str,
        placeholder: &str,
        kind: FieldKind,
        width: usize,
    ) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let editing = self.editing(focus);
        let (text, cursor) = editing.map_or((value, None), |e| (e.text.as_str(), Some(e.cursor)));
        let inner = width.saturating_sub(2).max(1);
        let fill = ink::wash();
        let rows = if text.is_empty() && cursor.is_none() {
            wrapped(
                placeholder,
                inner,
                ink::legible(fill.patch(Theme::activity_rail_dim())).add_modifier(Modifier::ITALIC),
            )
            .into_iter()
            .map(|line| line.spans)
            .collect()
        } else {
            field_rows(text, cursor, kind, inner, fill)
        };
        for row in rows {
            lines.push(boxed(row, width, inner, fill));
        }
        if let Some(invalid) = editing.and_then(|e| e.invalid) {
            lines.extend(wrapped(&format!("! {invalid}"), width, ink::danger()));
        }
        lines
    }
}

/// One row of a field `width` cells wide, `inner` of them for text: filled,
/// or in brackets where the terminal shows no fill.
pub(super) fn boxed(
    row: Vec<Span<'static>>,
    width: usize,
    inner: usize,
    fill: Style,
) -> Line<'static> {
    let pad = inner.saturating_sub(spans_display_width(&row));
    let (left, right) = if width < 3 {
        ("", "")
    } else if fill.bg.is_some() {
        (" ", " ")
    } else {
        ("[", "]")
    };
    let mut spans = vec![Span::styled(left, fill)];
    spans.extend(row);
    spans.push(Span::styled(format!("{}{right}", " ".repeat(pad)), fill));
    Line::from(spans)
}

/// A field's text on rows of at most `width` columns, breaking at its own
/// line ends and where a row is full, with the cell at `cursor` reversed.
pub(super) fn field_rows(
    text: &str,
    cursor: Option<usize>,
    kind: FieldKind,
    width: usize,
    style: Style,
) -> Vec<Vec<Span<'static>>> {
    let mut rows = Vec::new();
    let caret = style.add_modifier(Modifier::REVERSED);
    let mut first = 0;
    for line in text.split('\n') {
        let masked;
        let line = if kind == FieldKind::Obscured {
            masked = "•".repeat(line.chars().count());
            &masked
        } else {
            line
        };
        for range in wrap_line_at_whitespace_ranges(line, width) {
            let last = range.end == line.len();
            let row = &line[range];
            let end = first + row.chars().count();
            let mut spans = Vec::new();
            if let Some(index) = cursor.filter(|i| (first..end).contains(i)) {
                let mut at = first;
                for grapheme in row.graphemes(/*is_extended*/ true) {
                    let next = at + grapheme.chars().count();
                    spans.push(Span::styled(
                        grapheme.to_owned(),
                        if (at..next).contains(&index) {
                            caret
                        } else {
                            style
                        },
                    ));
                    at = next;
                }
            } else {
                spans.push(Span::styled(row.to_owned(), style));
            }
            if last && cursor == Some(end) {
                if display_width(row) >= width {
                    rows.push(std::mem::take(&mut spans));
                }
                spans.push(Span::styled(" ", caret));
            }
            rows.push(spans);
            first = end;
        }
        first += 1;
    }
    rows
}
