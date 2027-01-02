//! Text a person drags over to copy it. Positions are rows of the text, not of
//! the screen, so a selection stays on its text while that scrolls.
use std::ops::Range;

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SelectionPosition {
    pub line: usize,
    pub column: usize,
}

impl SelectionPosition {
    /// What `at` is on in `area`, whose top row shows row `top`.
    pub fn at(area: Rect, top: usize, at: Position) -> Option<Self> {
        area.contains(at).then(|| Self {
            line: top + usize::from(at.y - area.y),
            column: usize::from(at.x - area.x),
        })
    }

    /// The same, or for a pointer that left `area` what it is closest to.
    pub fn nearest(area: Rect, top: usize, at: Position) -> Option<Self> {
        if area.is_empty() {
            return None;
        }
        let x = at.x.clamp(area.x, area.right() - 1);
        let y = at.y.clamp(area.y, area.bottom() - 1);
        Self::at(area, top, Position { x, y })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSelection {
    anchor: SelectionPosition,
    focus: SelectionPosition,
    /// Leading columns of every row that hold layout chrome rather than
    /// text, such as the transcript gutter. Highlight and copy skip them.
    leading_gutter: usize,
}

impl TextSelection {
    pub fn new(position: SelectionPosition) -> Self {
        Self::with_leading_gutter(position, /*leading_gutter*/ 0)
    }

    /// Anchors a selection whose rows start text after `leading_gutter`
    /// columns. Pointer positions stay raw so a drag out of the gutter still
    /// counts as movement; only the selected columns skip the gutter.
    pub fn with_leading_gutter(position: SelectionPosition, leading_gutter: usize) -> Self {
        Self {
            anchor: position,
            focus: position,
            leading_gutter,
        }
    }

    pub fn update(&mut self, position: SelectionPosition) {
        self.focus = position;
    }

    /// Stays on the same rows after others came in above, or went.
    pub fn move_rows(&mut self, by: isize) {
        for position in [&mut self.anchor, &mut self.focus] {
            position.line = position.line.saturating_add_signed(by);
        }
    }

    pub fn has_moved(self) -> bool {
        self.anchor != self.focus
    }

    pub fn selected_line_range(self) -> Range<usize> {
        let (start, end) = self.ordered_positions();
        start.line..end.line.saturating_add(1)
    }

    pub fn selected_text(self, lines: &[Line<'_>], first_line: usize) -> Option<String> {
        self.selected_text_where(lines, first_line, |_| true, |_| true)
    }

    /// The same without what the view added to the text: rows that `has_row`
    /// turns down, and spans that `is_text` does, such as a button.
    pub fn selected_text_where(
        self,
        lines: &[Line<'_>],
        first_line: usize,
        has_row: impl Fn(usize) -> bool,
        is_text: impl Fn(&Span<'_>) -> bool,
    ) -> Option<String> {
        if !self.has_moved() {
            return None;
        }

        let lines_range = self.selected_line_range();
        let mut selected = Vec::with_capacity(lines_range.len());
        for line_index in lines_range {
            let Some(line) = lines.get(line_index.checked_sub(first_line)?) else {
                // Blank rows of the screen below the text.
                break;
            };
            if !has_row(line_index) {
                continue;
            }
            let columns = self.selected_columns(line_index, self.row_gutter(line))?;
            selected.push(
                selectable_text_for_display_columns(line, columns, &is_text)
                    .trim_end_matches(' ')
                    .to_string(),
            );
        }

        let text = selected.join("\n");
        (!text.is_empty()).then_some(text)
    }

    /// The transcript puts the entire gutter in one span. Indentation in
    /// the following content spans belongs to the text.
    pub fn row_gutter(self, line: &Line<'_>) -> usize {
        if self.leading_gutter == 0 || line.spans.len() < 2 {
            return self.leading_gutter;
        }
        line.spans
            .first()
            .filter(|span| span.content.trim_matches(' ').is_empty())
            .map_or(self.leading_gutter, |span| {
                span.content.len().max(self.leading_gutter)
            })
    }

    fn selected_columns(self, line: usize, gutter: usize) -> Option<Range<usize>> {
        if !self.has_moved() {
            return None;
        }
        let (start, end) = self.ordered_positions();
        if !(start.line..=end.line).contains(&line) {
            return None;
        }

        let start_column = if line == start.line {
            start.column.max(gutter)
        } else {
            gutter
        };
        let end_column = if line == end.line {
            end.column.saturating_add(1)
        } else {
            usize::MAX
        };
        Some(start_column..end_column)
    }

    fn ordered_positions(self) -> (SelectionPosition, SelectionPosition) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }
}

pub fn highlight_selection(
    buffer: &mut Buffer,
    area: Rect,
    first_visible_line: usize,
    selection: TextSelection,
    gutters: &[usize],
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    for row_offset in 0..area.height as usize {
        let line = first_visible_line.saturating_add(row_offset);
        let gutter = gutters
            .get(row_offset)
            .copied()
            .unwrap_or(selection.leading_gutter);
        let Some(columns) = selection.selected_columns(line, gutter) else {
            continue;
        };
        let start = columns.start.min(area.width as usize);
        let end = columns.end.min(area.width as usize);
        for column_offset in start..end {
            buffer[(
                area.x.saturating_add(column_offset as u16),
                area.y.saturating_add(row_offset as u16),
            )]
                .set_style(Style::default().add_modifier(Modifier::REVERSED));
        }
    }
}

/// Rebuilds the visible rows of a rendered buffer as plain lines so a
/// screen-space selection can extract text from any part of the frame.
pub fn screen_lines(buffer: &Buffer, area: Rect) -> Vec<Line<'static>> {
    let mut lines = Vec::with_capacity(area.height as usize);
    for row in area.top()..area.bottom() {
        let mut text = String::new();
        let mut covered_by_wide_symbol = 0usize;
        for column in area.left()..area.right() {
            if covered_by_wide_symbol > 0 {
                covered_by_wide_symbol -= 1;
                continue;
            }
            let symbol = buffer[(column, row)].symbol();
            covered_by_wide_symbol = UnicodeWidthStr::width(symbol).saturating_sub(1);
            text.push_str(symbol);
        }
        lines.push(Line::raw(text));
    }
    lines
}

/// A body as painted: its screen area, the body line in its top row, and
/// the slice of body lines available to copy, starting at `first_line`.
#[derive(Clone, Copy, Debug)]
pub struct SelectionBody<'a> {
    pub area: Rect,
    pub top_line: usize,
    pub first_line: usize,
    pub lines: &'a [Line<'a>],
    /// See [`TextSelection::selected_text_where`].
    pub is_text: fn(&Span<'_>) -> bool,
}

impl SelectionBody<'_> {
    fn nearest(self, at: Position) -> Option<SelectionPosition> {
        SelectionPosition::nearest(self.area, self.top_line, at)
    }
}

/// Selection state for one body. Owners forward left-button press, drag, and
/// release, and paint [`DragSelection::highlight`] over the body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DragSelection {
    selection: Option<TextSelection>,
    /// A press anchored in the body is still held, so drags extend it.
    dragging: bool,
}

impl DragSelection {
    /// A selection is anchored or highlighted.
    pub fn is_active(self) -> bool {
        self.selection.is_some()
    }

    pub fn dragging_lines(self) -> Option<std::ops::Range<usize>> {
        self.selection
            .filter(|_| self.dragging)
            .map(TextSelection::selected_line_range)
    }

    /// Drops the selection, e.g. when the body text changed underneath it or
    /// another control took the press.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Anchors a selection when the press lands on body text; any other press
    /// drops the previous highlight.
    pub fn press(&mut self, body: SelectionBody<'_>, at: Position) {
        self.selection = SelectionPosition::at(body.area, body.top_line, at)
            .filter(|_| !body.lines.is_empty())
            .map(TextSelection::new);
        self.dragging = self.selection.is_some();
    }

    pub fn drag(&mut self, body: SelectionBody<'_>, at: Position) {
        if self.dragging {
            self.extend(body, at);
        }
    }

    /// Ends the drag and returns the text it selected. A click without
    /// movement selects nothing and drops the anchor; a selection that copied
    /// text stays highlighted until the next press.
    pub fn release(&mut self, body: SelectionBody<'_>, at: Position) -> Option<String> {
        if !std::mem::take(&mut self.dragging) {
            return None;
        }
        self.extend(body, at);
        let text = self.selection.and_then(|selection| {
            selection.selected_text_where(body.lines, body.first_line, |_| true, body.is_text)
        });
        if text.is_none() {
            self.selection = None;
        }
        text
    }

    /// Reverses the selected cells of `area`, whose top row shows `top_line`.
    pub fn highlight(self, buffer: &mut Buffer, area: Rect, top_line: usize) {
        if let Some(selection) = self.selection {
            highlight_selection(buffer, area, top_line, selection, &[]);
        }
    }

    fn extend(&mut self, body: SelectionBody<'_>, at: Position) {
        if let (Some(selection), Some(position)) = (self.selection.as_mut(), body.nearest(at)) {
            selection.update(position);
        }
    }
}

fn selectable_text_for_display_columns(
    line: &Line<'_>,
    columns: Range<usize>,
    is_text: impl Fn(&Span<'_>) -> bool,
) -> String {
    let mut column: usize = 0;
    let mut selected = String::new();
    for span in &line.spans {
        let text: String = span
            .content
            .chars()
            .filter(|character| !character.is_control())
            .collect();
        let width = UnicodeWidthStr::width(text.as_str());
        let span_columns = column..column.saturating_add(width);
        if is_text(span) {
            let relative_columns =
                columns.start.saturating_sub(column)..columns.end.saturating_sub(column);
            selected.push_str(&text_for_display_columns(&text, relative_columns));
        }
        column = span_columns.end;
        if column >= columns.end {
            break;
        }
    }
    selected
}

fn text_for_display_columns(text: &str, columns: Range<usize>) -> String {
    let mut column: usize = 0;
    let mut selected = String::new();
    for grapheme in text.graphemes(true) {
        let width = UnicodeWidthStr::width(grapheme);
        let next_column = column.saturating_add(width);
        if next_column > columns.start && column < columns.end {
            selected.push_str(grapheme);
        }
        column = next_column;
        if column >= columns.end {
            break;
        }
    }
    selected
}

#[cfg(test)]
#[path = "selection_tests.rs"]
mod tests;
