//! The inline (non-overlay) list picker: filter line, sectioned item rows in
//! a scroll window, position count, selected detail, and key-hint footer.

use ratatui::text::{Line, Span};

use super::{styled_line, truncate_one_line, wrap_line_at_whitespace, LineFill};
use crate::tui::{
    composer_chrome::wrap_footer_parts,
    composer_pointer::{ComposerHit, PickerRowTarget},
    picker::{label_column_width, picker_item_rows, PickerDetail, RowLayout, RowWidthMode},
    theme::Theme,
    PickerItem, UiPicker,
};

/// Rows the inline list picker spends on its own chrome, matching what
/// `list_picker_frame` emits around the item rows.
fn list_picker_chrome_rows(scope_rows: usize, detail_rows: usize, footer_rows: usize) -> usize {
    // filter + blank + count + blank + footer lines, plus the scope, and
    // detail + blank, when shown.
    4 + footer_rows + scope_rows + if detail_rows > 0 { detail_rows + 1 } else { 0 }
}

/// Item rows a picker can list when it has `rows` rows for itself.
///
/// The list grows with its room instead of staying at the number that fits
/// the default height fallback, so a tall window shows a long model or session
/// list without scrolling.
fn picker_visible_item_cap(
    scope_rows: usize,
    rows: usize,
    detail_rows: usize,
    footer_rows: usize,
) -> usize {
    rows.saturating_sub(list_picker_chrome_rows(
        scope_rows,
        detail_rows,
        footer_rows,
    ))
    .max(1)
}

/// Inline list picker rows plus one pointer hit per painted item row.
///
/// Hit line indices count from the first picker line, and the selected row's
/// hit is marked active. Section headers, the filter, and the footer take no
/// hits.
pub(in crate::tui) struct ListPickerFrame {
    pub(in crate::tui) lines: Vec<Line<'static>>,
    pub(in crate::tui) hits: Vec<ComposerHit<PickerRowTarget>>,
}

/// Renders the inline list picker. Hover is painted on top from the hits.
///
/// The item window comes from [`UiPicker::nav_window_start`], so it only
/// scrolls when the selection leaves it, and a click can hold it in place.
///
/// `rows` is the room the picker has. `root_escape` is what Esc does on a
/// picker with no parent, where that is more than to close it.
pub(in crate::tui) fn list_picker_frame(
    picker: &UiPicker,
    width: usize,
    rows: usize,
    root_escape: Option<&str>,
) -> ListPickerFrame {
    let footer_text = list_picker_footer_text(picker, width, root_escape);
    let footer_lines = list_picker_footer_lines(&footer_text, width);
    let matching_indices = picker.matching_indices();
    let row_layout = RowLayout {
        width,
        width_mode: RowWidthMode::AlignedColumn(label_column_width(&picker.items, width)),
        show_badges: true,
        show_preview: true,
        fill: LineFill::Natural,
        label_overflow: picker.label_overflow,
    };
    let item_rows = picker_item_rows(
        &picker.items,
        &matching_indices,
        picker.selected,
        row_layout,
        /*hovered_row*/ None,
    );
    let said_by_row = item_rows
        .row_items
        .iter()
        .zip(&item_rows.rows)
        .any(|(item, line)| {
            *item == Some(picker.selected) && says_its_detail(line, &picker.items[picker.selected])
        });
    // As many rows as leave one item row; at least one.
    let scope_cap = picker_visible_item_cap(
        /*scope_rows*/ 1,
        rows,
        usize::from(picker.has_item_details()),
        footer_text.len(),
    );
    let scope_lines = picker
        .scope()
        .map(|scope| scope.lines(width, scope_cap))
        .unwrap_or_default();
    let detail_lines = if said_by_row && !picker.shows_error() {
        vec![Line::raw("")]
    } else {
        list_picker_detail_lines(picker, width, rows, scope_lines.len(), footer_text.len())
    };
    let item_cap = picker_visible_item_cap(
        scope_lines.len(),
        rows,
        detail_lines.len(),
        footer_text.len(),
    );
    let mut lines = Vec::with_capacity(item_cap + 7);
    let mut hits = Vec::new();
    lines.push(picker_filter_line(picker, width));
    lines.extend(scope_lines);
    lines.push(Line::raw(""));

    if matching_indices.is_empty() {
        let message = picker.empty_match_message();
        lines.extend(
            wrap_line_at_whitespace(message, width.saturating_sub(2).max(1))
                .into_iter()
                .take(item_cap)
                .map(|part| {
                    let part = truncate_one_line(&format!("  {}", part.trim()), width);
                    styled_line(part, width, Theme::dim(), LineFill::Natural)
                }),
        );
        lines.push(Line::raw(""));
        lines.extend(footer_lines);
        return ListPickerFrame { lines, hits };
    }

    let start = picker.nav_window_start(item_cap);
    for (line, item) in item_rows
        .rows
        .into_iter()
        .zip(item_rows.row_items)
        .skip(start)
        .take(item_cap)
    {
        if let Some(item) = item {
            hits.push(
                ComposerHit::rows(
                    lines.len()..lines.len() + 1,
                    PickerRowTarget {
                        item,
                        window_start: start,
                    },
                )
                .with_active(item == picker.selected),
            );
        }
        lines.push(line);
    }

    let selected_position = matching_indices
        .iter()
        .position(|index| *index == picker.selected)
        .unwrap_or(0);
    lines.push(styled_line(
        truncate_one_line(
            &format!("  ({}/{})", selected_position + 1, matching_indices.len()),
            width,
        ),
        width,
        Theme::dim(),
        LineFill::Natural,
    ));
    lines.push(Line::raw(""));
    if !detail_lines.is_empty() {
        lines.extend(detail_lines);
        lines.push(Line::raw(""));
    }
    lines.extend(footer_lines);
    ListPickerFrame { lines, hits }
}

/// Whether `line`, the painted row of `item`, says all its detail does.
fn says_its_detail(line: &Line<'_>, item: &PickerItem) -> bool {
    let painted = line.to_string();
    let badge = item.badge.as_ref().map(|badge| badge.text.trim_end());
    let texts = [Some(item.label.as_str()), badge, item.preview.as_deref()];
    item.detail_repeats_row && (texts.into_iter().flatten()).all(|text| painted.contains(text))
}

/// The selected row's detail, cut to one line; none for a picker without
/// details. An error, and one that wraps
/// ([`detail_wraps`](crate::tui::PickerItem::detail_wraps)), may take as many
/// rows as leave one item row when the picker has `rows` rows for itself.
fn list_picker_detail_lines(
    picker: &UiPicker,
    width: usize,
    rows: usize,
    scope_rows: usize,
    footer_rows: usize,
) -> Vec<Line<'static>> {
    if !picker.has_item_details() {
        return Vec::new();
    }
    let indent = if width > 2 { "  " } else { "" };
    let inner_width = width - indent.len();
    let wraps =
        picker.shows_error() || (picker.selected_item()).is_some_and(|item| item.detail_wraps);
    if wraps {
        let rows = picker_visible_item_cap(scope_rows, rows, /*detail_rows*/ 1, footer_rows);
        return picker
            .wrapped_detail_lines(inner_width)
            .iter()
            .take(rows)
            .cloned()
            .map(|mut line| {
                line.spans.insert(0, Span::raw(indent));
                line
            })
            .collect();
    }
    let detail = picker
        .selected_detail()
        .map(PickerDetail::plain_text)
        .unwrap_or_default();
    let detail = format!("{indent}{}", truncate_one_line(&detail, inner_width));
    vec![styled_line(detail, width, Theme::dim(), LineFill::Natural)]
}

fn list_picker_footer_text(
    picker: &UiPicker,
    width: usize,
    root_escape: Option<&str>,
) -> Vec<String> {
    let parts = picker.list_footer_parts(root_escape);
    let inner_width = width.saturating_sub(2);
    let indent = width > 2;
    wrap_footer_parts(parts.iter().map(String::as_str), inner_width)
        .into_iter()
        .map(|line| if indent { format!("  {line}") } else { line })
        .collect()
}

fn list_picker_footer_lines(footer_text: &[String], width: usize) -> Vec<Line<'static>> {
    footer_text
        .iter()
        .map(|line| {
            styled_line(
                truncate_one_line(line, width),
                width,
                Theme::dim(),
                LineFill::Natural,
            )
        })
        .collect()
}

fn picker_filter_line(picker: &UiPicker, width: usize) -> Line<'static> {
    if width <= 1 {
        return Line::from(Span::styled(">", Theme::text_strong()));
    }

    Line::from(vec![
        Span::styled(">", Theme::text_strong()),
        Span::raw(" "),
        Span::styled(
            truncate_one_line(&picker.filter, width.saturating_sub(2)),
            Theme::text_strong(),
        ),
    ])
}
