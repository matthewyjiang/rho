//! Shared picker row mechanics: section headers, item rows, badge styling,
//! and the scroll window that keeps the selected row visible.
//!
//! Both the overlay nav pane and the inline list picker build their rows here,
//! so grouping, badges, and scrolling cannot drift between the two layouts.
//! Feature policy (what items mean, which badges exist) stays at call sites.

use ratatui::{
    style::Style,
    text::{Line, Span},
};

use super::{PickerBadgeTone, PickerItem};
use crate::tui::{
    render::{display_width, styled_line, truncate_keep_end, truncate_one_line, LineFill},
    theme::Theme,
};

/// Widest label column an aligned list row reserves before badge and preview.
const MAX_LABEL_COLUMN: usize = 60;
const MIN_LABEL_COLUMN: usize = 12;
/// Longest badge text that a pane-filling nav row shows at its label's cost.
const NAV_BADGE_CAP: usize = 16;

pub(in crate::tui) fn picker_badge_style(tone: PickerBadgeTone) -> Style {
    match tone {
        PickerBadgeTone::Normal => Theme::text(),
        PickerBadgeTone::Internal | PickerBadgeTone::Editable => Theme::accent(),
        PickerBadgeTone::Selected => Theme::warning(),
        PickerBadgeTone::Favorite | PickerBadgeTone::Healthy => Theme::success(),
        PickerBadgeTone::Warning => Theme::warning(),
        PickerBadgeTone::Error => Theme::error(),
        PickerBadgeTone::Muted => Theme::dim(),
    }
}

/// How an item row uses its horizontal space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum RowWidthMode {
    /// The label pads to the pane width (minus badge) so the selection reads
    /// as a block. Used by the overlay nav pane.
    FillPane,
    /// The label aligns to a shared column; badge and preview follow. Used by
    /// the inline list.
    AlignedColumn(usize),
}

/// Which end of a label wider than its column survives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) enum LabelOverflow {
    /// Keep the start and end in an ellipsis.
    #[default]
    KeepStart,
    /// Keep the end, for paths whose file name matters most.
    KeepEnd,
}

impl LabelOverflow {
    fn truncate(self, label: &str, width: usize) -> String {
        match self {
            Self::KeepStart => truncate_one_line(label, width),
            Self::KeepEnd => truncate_keep_end(label, width),
        }
    }
}

/// Presentation choices for one batch of picker rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) struct RowLayout {
    pub(in crate::tui) width: usize,
    pub(in crate::tui) width_mode: RowWidthMode,
    pub(in crate::tui) show_badges: bool,
    pub(in crate::tui) show_preview: bool,
    pub(in crate::tui) fill: LineFill,
    pub(in crate::tui) label_overflow: LabelOverflow,
}

/// Item and section-header rows, and which item each row paints.
pub(in crate::tui) struct PickerRows {
    pub(in crate::tui) rows: Vec<Line<'static>>,
    /// Item index painted on each row of `rows`; `None` for section headers.
    pub(in crate::tui) row_items: Vec<Option<usize>>,
}

/// Shared label column width for aligned list rows.
///
/// The widest label is taken across every item, not just the visible window,
/// so the column does not jump while scrolling.
pub(in crate::tui) fn label_column_width(items: &[PickerItem], width: usize) -> usize {
    let reserved_preview_width = width.saturating_sub(18);
    let available_width = if reserved_preview_width >= MIN_LABEL_COLUMN {
        reserved_preview_width
    } else {
        width.saturating_sub(2).max(1)
    };
    let max_label_width = MAX_LABEL_COLUMN.min(available_width);
    let min_label_width = MIN_LABEL_COLUMN.min(max_label_width).max(1);
    items
        .iter()
        .map(|item| display_width(&item.label))
        .max()
        .unwrap_or(min_label_width)
        .clamp(min_label_width, max_label_width)
}

/// Pads the badges within each section to one width, so that the previews
/// after them line up.
pub(in crate::tui) fn align_badges(items: &mut [PickerItem]) {
    for section in items.chunk_by_mut(|one, next| one.section == next.section) {
        let badges = section.iter().filter_map(|item| item.badge.as_ref());
        let width = badges.map(|badge| display_width(&badge.text)).max();
        for item in section.iter_mut().filter(|item| item.preview.is_some()) {
            if let (Some(badge), Some(width)) = (&mut item.badge, width) {
                let pad = width - display_width(&badge.text);
                badge.text.push_str(&" ".repeat(pad));
            }
        }
    }
}

/// One row of picker row space: either a section header or a matching item.
///
/// Row space is the single source of truth for counting, hit testing,
/// scrolling, and rendering, so those four cannot disagree about where a row
/// sits.
pub(in crate::tui) enum PickerRow<'a> {
    Header(&'a str),
    Item {
        /// Index into the full item list, not into `matching`.
        index: usize,
        item: &'a PickerItem,
    },
}

/// Walk row space: the matching items, with a header row wherever the section
/// changes. Indices outside `items` are skipped.
pub(in crate::tui) fn rows<'a>(
    items: &'a [PickerItem],
    matching: impl IntoIterator<Item = usize> + 'a,
) -> impl Iterator<Item = PickerRow<'a>> + 'a {
    let mut current_section: Option<&'a str> = None;
    matching.into_iter().flat_map(move |index| {
        let Some(item) = items.get(index) else {
            return Option::<PickerRow<'a>>::None.into_iter().chain(None);
        };
        let mut header = None;
        if item.section.as_deref() != current_section {
            current_section = item.section.as_deref();
            header = current_section.map(PickerRow::Header);
        }
        header
            .into_iter()
            .chain(Some(PickerRow::Item { index, item }))
    })
}

/// Rows [`picker_item_rows`] will emit: matching items plus section headers.
pub(in crate::tui) fn picker_row_count(items: &[PickerItem], matching: &[usize]) -> usize {
    rows(items, matching.iter().copied()).count()
}

/// Row-space index of the selected item among the matching rows, counting
/// section headers.
pub(in crate::tui) fn selected_row_index(
    items: &[PickerItem],
    matching: &[usize],
    selected: usize,
) -> usize {
    item_row_index(items, matching, selected).unwrap_or(0)
}

/// Row-space index of item `item` among the matching rows, counting section
/// headers, or `None` when it does not match.
pub(in crate::tui) fn item_row_index(
    items: &[PickerItem],
    matching: &[usize],
    item: usize,
) -> Option<usize> {
    rows(items, matching.iter().copied())
        .position(|row| matches!(row, PickerRow::Item { index, .. } if index == item))
}

/// Item index shown at `row_index` in row space, or `None` for section
/// headers and out-of-range rows.
pub(in crate::tui) fn item_index_at_row(
    items: &[PickerItem],
    matching: &[usize],
    row_index: usize,
) -> Option<usize> {
    match rows(items, matching.iter().copied()).nth(row_index)? {
        PickerRow::Header(_) => None,
        PickerRow::Item { index, .. } => Some(index),
    }
}

/// Build the rows for the matching items, inserting a header row whenever the
/// section changes. `hovered_row` highlights that row-space row under the
/// pointer.
pub(in crate::tui) fn picker_item_rows(
    items: &[PickerItem],
    matching: &[usize],
    selected: usize,
    layout: RowLayout,
    hovered_row: Option<usize>,
) -> PickerRows {
    let mut lines = Vec::with_capacity(matching.len());
    let mut row_items = Vec::with_capacity(matching.len());
    for row in rows(items, matching.iter().copied()) {
        match row {
            PickerRow::Header(section) => {
                lines.push(section_header_line(section, layout));
                row_items.push(None);
            }
            PickerRow::Item { index, item } => {
                let hovered = hovered_row == Some(lines.len());
                lines.push(item_line(item, index == selected, hovered, layout));
                row_items.push(Some(index));
            }
        }
    }
    PickerRows {
        rows: lines,
        row_items,
    }
}

/// First visible row when `viewport_rows` rows show and the selected row must
/// stay on screen.
pub(in crate::tui) fn scroll_window_start(selected_row: usize, viewport_rows: usize) -> usize {
    selected_row
        .saturating_add(1)
        .saturating_sub(viewport_rows.max(1))
}

fn section_header_line(section: &str, layout: RowLayout) -> Line<'static> {
    let label = truncate_one_line(section, layout.width.saturating_sub(2));
    styled_line(
        format!("  {label}"),
        layout.width,
        Theme::dim(),
        layout.fill,
    )
}

fn item_line(item: &PickerItem, selected: bool, hovered: bool, layout: RowLayout) -> Line<'static> {
    let width = layout.width;
    if width == 0 {
        return Line::raw("");
    }
    let marker = if selected {
        crate::tui::composer_chrome::SELECTION_MARKER_ACTIVE
    } else {
        crate::tui::composer_chrome::SELECTION_MARKER_INACTIVE
    };
    let style = if selected {
        Theme::accent()
    } else if hovered {
        Theme::text_strong()
    } else {
        Theme::text()
    };
    if width == 1 {
        return Line::from(Span::styled(marker.to_string(), style));
    }

    let available = width.saturating_sub(2);
    match layout.width_mode {
        RowWidthMode::FillPane => fill_pane_line(item, marker, style, available, layout),
        RowWidthMode::AlignedColumn(column) => {
            aligned_column_line(item, marker, style, column, layout)
        }
    }
}

/// Overlay nav row: badge keeps its width, label pads through the remainder.
fn fill_pane_line(
    item: &PickerItem,
    marker: &str,
    style: Style,
    available: usize,
    layout: RowLayout,
) -> Line<'static> {
    let badge = layout
        .show_badges
        .then_some(item.badge.as_ref())
        .flatten()
        .and_then(|badge| {
            let free = available.saturating_sub(display_width(&item.label) + 1);
            let budget = display_width(&badge.text)
                .min(free.max(NAV_BADGE_CAP))
                .min(available.saturating_sub(2));
            (budget > 0).then(|| (truncate_one_line(&badge.text, budget), badge.tone))
        });
    let badge_width = badge
        .as_ref()
        .map_or(0, |(text, _)| display_width(text).saturating_add(1));
    let label_budget = available.saturating_sub(badge_width);
    let label = layout.label_overflow.truncate(&item.label, label_budget);
    let mut spans = vec![Span::styled(
        format!(
            "{marker} {label}{}",
            " ".repeat(label_budget.saturating_sub(display_width(&label)))
        ),
        style,
    )];
    if let Some((text, tone)) = badge {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(text, picker_badge_style(tone)));
    }
    Line::from(spans)
}

/// Inline list row: label column, then badge, then preview in the free width.
fn aligned_column_line(
    item: &PickerItem,
    marker: &str,
    style: Style,
    column: usize,
    layout: RowLayout,
) -> Line<'static> {
    let width = layout.width;
    let label_width = column.min(width.saturating_sub(2));
    let label = layout.label_overflow.truncate(&item.label, label_width);
    let mut used_width = 2 + label_width;
    let mut spans = vec![Span::styled(
        format!(
            "{marker} {label}{}",
            " ".repeat(label_width.saturating_sub(display_width(&label)))
        ),
        style,
    )];
    if layout.show_badges {
        if let Some(badge) = &item.badge {
            let remaining = width.saturating_sub(used_width.saturating_add(2));
            if remaining > 1 {
                // Badges use free width instead of a magic cap; preview text,
                // when present, takes whatever remains after the badge.
                let badge_text = truncate_one_line(&badge.text, remaining);
                used_width += 2 + display_width(&badge_text);
                spans.push(Span::raw("  "));
                spans.push(Span::styled(badge_text, picker_badge_style(badge.tone)));
            }
        }
    }
    if layout.show_preview {
        if let Some(preview) = &item.preview {
            let remaining = width.saturating_sub(used_width.saturating_add(2));
            if remaining > 1 {
                spans.push(Span::raw("  "));
                spans.push(Span::styled(
                    truncate_one_line(preview, remaining),
                    Theme::dim(),
                ));
            }
        }
    }
    if layout.fill.pads_to_width() {
        let content_width = spans
            .iter()
            .map(|span| display_width(span.content.as_ref()))
            .sum::<usize>();
        if content_width < width {
            spans.push(Span::raw(" ".repeat(width - content_width)));
        }
    }
    Line::from(spans)
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
