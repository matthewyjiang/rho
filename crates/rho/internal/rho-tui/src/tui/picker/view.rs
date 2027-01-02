//! How a picker in a box looks: a search field, the rows, the detail of the
//! selected one beside or above them, and a footer. [`Shown`] is all it reads
//! of the picker and [`draw`] fills whatever area it gets.
//!
//! What a row means and what choosing it does stays with the picker's owner.

use crossterm::event::KeyCode;
use ratatui::{
    layout::{Constraint, Layout, Margin, Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    Frame,
};
use rho_tui_parts::{Action, Hits, Item, List, Pane, PaneLook, RowFill, Scroll, Text};

use super::{
    detail::detail_lines,
    rows::{
        item_line, label_column_width, picker_badge_style, picker_row_count, section_header_line,
        RowLayout, RowWidthMode,
    },
    PickerBadge, PickerBadgePlacement, PickerDetail, PickerItem,
};
use crate::tui::{
    composer_chrome::join_footer_parts,
    render::{display_width, truncate_one_line, LineFill},
    theme::Theme,
};

const SEARCH: &str = " Search  > ";
/// Narrowest body with the rows beside the detail; below it they stack.
const MIN_TWO_COLUMNS: u16 = 60;
const MIN_LIST_WIDTH: u16 = 14;
const MAX_LIST_WIDTH: u16 = 28;
/// Sized from this repo's changed paths over three months (p50 39 columns,
/// p90 53, basename p90 24): after the marker and a `M +123 -45` badge, 48
/// columns keep ~35 for the path, so basenames always fit and most full paths
/// do.
const MAX_VIEWER_LIST_WIDTH: u16 = 48;
/// Narrowest list that still spends a column on a scrollbar.
const MIN_SCROLLBAR_WIDTH: u16 = 5;
/// Fewest rows of the body where a detail needs reading room, and elsewhere.
const MIN_DETAIL_ROWS: u16 = 12;
const MIN_LIST_ROWS: u16 = 3;
/// The borders, the search field, the labels, the footer and two rules.
const CHROME_ROWS: u16 = 7;
/// A blank row, then the note.
const FOOTNOTE_ROWS: u16 = 2;

/// How a box splits its space between the rows and the detail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) enum OverlayShape {
    /// Narrow rows; the height follows their number.
    #[default]
    Compact,
    /// The detail is the main content, such as a document: the box takes the
    /// full height, and the rows get room for long labels such as paths.
    Viewer,
}

/// What the parts of a box are called.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) struct OverlayChrome {
    pub(in crate::tui) nav_label: String,
    /// Only used when there is a detail.
    pub(in crate::tui) detail_label: Option<String>,
    pub(in crate::tui) nav_keys_hint: String,
}

/// Everything a picker shows.
pub(super) struct Shown<'a> {
    pub(super) title: &'a str,
    /// In place of the search field until something is typed.
    pub(super) note: Option<&'a str>,
    pub(super) footnote: Option<&'a str>,
    pub(super) filter: &'a str,
    pub(super) items: &'a [PickerItem],
    /// Those the filter leaves, by their place in `items`.
    pub(super) matching: &'a [usize],
    /// A place in `items`, past the last while nothing is selected.
    pub(super) selected: usize,
    /// `3/12`, of the matches.
    pub(super) position: String,
    /// Shown in place of the rows when there are none.
    pub(super) empty: &'a str,
    /// Whether any row has a detail. The selected one may have none.
    pub(super) has_detail: bool,
    pub(super) detail: Option<&'a PickerDetail>,
    pub(super) badges: PickerBadgePlacement,
    pub(super) labels: Option<&'a OverlayChrome>,
    pub(super) shape: OverlayShape,
    /// What the keys do that are the picker's own.
    pub(super) hints: &'a str,
}

/// Which pane the keys scroll. Only boxes with a detail have two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) enum OverlayFocus {
    #[default]
    Nav,
    Detail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Click {
    /// A place in the picker's items.
    Row(usize),
    Pane(OverlayFocus),
}

impl Action for Click {
    type Key = KeyCode;

    fn key(&self) -> KeyCode {
        match self {
            Self::Row(_) => KeyCode::Enter,
            Self::Pane(OverlayFocus::Nav) => KeyCode::Left,
            Self::Pane(OverlayFocus::Detail) => KeyCode::Right,
        }
    }
}

/// What a box keeps from one frame to the next.
#[derive(Clone, Debug, Default)]
pub(super) struct PickerView {
    pub(super) list: Scroll,
    pub(super) detail: Text,
    /// What `detail` was wrapped from.
    wrapped: Option<(Option<PickerDetail>, Option<PickerBadge>)>,
    pub(super) focus: OverlayFocus,
    pub(super) clicks: Hits<Click>,
}

impl PickerView {
    /// The selection moved: shows it, and its detail from the top.
    pub(super) fn follow(&mut self) {
        self.list.follow();
        self.detail.scroll = Scroll::default();
    }

    /// What the wheel moves at `at`: the pane there, or else the focused one.
    pub(super) fn scroll_at(&mut self, at: Position) -> &mut Scroll {
        let pane = match self.clicks.at(at) {
            Some(Click::Row(_)) => OverlayFocus::Nav,
            Some(Click::Pane(pane)) => *pane,
            None => self.focus,
        };
        match pane {
            OverlayFocus::Nav => &mut self.list,
            OverlayFocus::Detail => &mut self.detail.scroll,
        }
    }
}

/// Where a box goes over `area`. Its height follows all the items, whatever
/// the filter leaves, so that it stays while one types.
pub(super) fn box_area(area: Rect, shown: &Shown<'_>) -> Rect {
    let most = area.inner(Margin::new(
        (area.width / 20).clamp(1, 4),
        (area.height / 12).clamp(1, 3),
    ));
    let all: Vec<usize> = (0..shown.items.len()).collect();
    let rows = u16::try_from(picker_row_count(shown.items, &all)).unwrap_or(u16::MAX);
    let least = match shown.has_detail {
        true => MIN_DETAIL_ROWS,
        false => MIN_LIST_ROWS,
    };
    let footnote = shown.footnote.map_or(0, |_| FOOTNOTE_ROWS);
    let wanted = rows.max(least).saturating_add(CHROME_ROWS + footnote);
    let height = match shown.shape {
        OverlayShape::Compact => wanted.min(most.height),
        OverlayShape::Viewer => most.height,
    };
    let [_, outer, _] = Layout::vertical([
        Constraint::Length((most.height - height) / 2),
        Constraint::Length(height),
        Constraint::Fill(1),
    ])
    .areas(most);
    outer
}

/// Draws the picker over all of `area`.
pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    shown: &Shown<'_>,
    view: &mut PickerView,
    pointer: Option<Position>,
) {
    view.clicks = Hits::default();
    let title = truncate_one_line(shown.title, usize::from(area.width).saturating_sub(4));
    let look = PaneLook {
        surface: Theme::surface(),
        line: Theme::dim(),
        bar: Theme::scrollbar(),
    };
    let mut pane = Pane::boxed(frame, area, &title, look, pointer);
    let search = pane.above(frame, /*rows*/ 1);
    let footer = pane.below(frame, /*rows*/ 1);
    let footer = pane.at(footer);
    draw_search(frame, pane.at(search), shown);
    // The note goes before it would take the last row of the list.
    let footnote = shown.footnote;
    if let Some(text) = footnote.filter(|_| pane.body.height > FOOTNOTE_ROWS + 1) {
        let [body, _, note] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(FOOTNOTE_ROWS - 1),
            Constraint::Length(1),
        ])
        .areas(pane.body);
        pane.at(note).lines(frame, &[note_line(text, note)]);
        pane.body = body;
    }

    let labels = shown.labels;
    let list_label = labels.map_or(" NAV", |labels| &labels.nav_label);
    let detail_label = labels.and_then(|labels| labels.detail_label.as_deref());
    let detail_label = detail_label.unwrap_or(" DETAILS");
    let on_detail = view.focus == OverlayFocus::Detail;
    let (list, detail) = if !shown.has_detail {
        (labelled(frame, pane, list_label, /*strong*/ true), None)
    } else if pane.body.width >= MIN_TWO_COLUMNS {
        let (share, most) = match shown.shape {
            OverlayShape::Compact => (30, MAX_LIST_WIDTH),
            OverlayShape::Viewer => (40, MAX_VIEWER_LIST_WIDTH),
        };
        let share = (u32::from(pane.body.width) * share / 100) as u16;
        let [list, detail] = pane.columns(frame, share.clamp(MIN_LIST_WIDTH, most));
        // The keys scroll the one whose label stands out.
        let list = labelled(frame, pane.at(list), list_label, !on_detail);
        let detail = labelled(frame, pane.at(detail), detail_label, on_detail);
        (list, Some(detail))
    } else {
        let mut pane = labelled(frame, pane, detail_label, /*strong*/ true);
        let detail = match pane.body.height {
            // Too low for both.
            0 | 1 => None,
            // Too low for a rule between them.
            2 => {
                let [detail, list] = Layout::vertical([Constraint::Length(1); 2]).areas(pane.body);
                pane.body = list;
                Some(pane.at(detail))
            }
            rows => {
                let detail = pane.above(frame, ((rows - 1) * 3 / 5).max(1));
                Some(pane.at(detail))
            }
        };
        (pane, detail)
    };
    draw_list(frame, &list, shown, view, pointer);
    let lines = detail.map(|detail| draw_detail(frame, &detail, shown, view));
    let text = footer_text(shown, lines, footer.body.width.into());
    let text = Line::styled(text, Theme::dim());
    footer.lines(frame, &[text]);
}

/// Draws `label` over the pane, and returns what is left of it.
fn labelled(frame: &mut Frame<'_>, mut pane: Pane, label: &str, strong: bool) -> Pane {
    let [row, body] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(pane.body);
    let style = if strong {
        Theme::text_strong()
    } else {
        Theme::dim()
    };
    let label = truncate_one_line(label, row.width.into());
    pane.at(row).lines(frame, &[Line::styled(label, style)]);
    pane.body = body;
    pane
}

fn note_line(text: &str, area: Rect) -> Line<'static> {
    let text = truncate_one_line(&format!(" {text}"), area.width.into());
    Line::styled(text, Theme::dim())
}

fn draw_search(frame: &mut Frame<'_>, mut pane: Pane, shown: &Shown<'_>) {
    let area = pane.body;
    if let Some(note) = shown.note {
        return pane.lines(frame, &[note_line(note, area)]);
    }
    let width = usize::from(area.width);
    let filter = truncate_one_line(shown.filter, width.saturating_sub(display_width(SEARCH)));
    let caret = display_width(SEARCH) + display_width(shown.filter);
    let caret = Some(caret.min(width.saturating_sub(1)));
    let line = Line::from(vec![
        Span::styled(SEARCH, Theme::dim()),
        Span::styled(filter, Theme::text_strong()),
    ]);
    pane.field::<Click>(frame, line, caret, /*target*/ None);
}

fn draw_list(
    frame: &mut Frame<'_>,
    pane: &Pane,
    shown: &Shown<'_>,
    view: &mut PickerView,
    pointer: Option<Position>,
) {
    let area = pane.body;
    view.clicks.push(area, Click::Pane(OverlayFocus::Nav));
    let items: Vec<(usize, &PickerItem)> = shown
        .matching
        .iter()
        .filter_map(|&index| Some((index, shown.items.get(index)?)))
        .collect();
    if items.is_empty() {
        view.list = Scroll::default();
        let text = truncate_one_line(&format!("  {}", shown.empty), area.width.into());
        return pane.lines(frame, &[Line::styled(text, Theme::dim())]);
    }
    let heading = |at: usize| {
        let before = at.checked_sub(1).map(|before| &items[before].1.section);
        let section = &items[at].1.section;
        section.as_deref().filter(|_| before != Some(section))
    };
    let mut list = List::default();
    for at in 0..items.len() {
        list.measure(usize::from(heading(at).is_some()), /*rows*/ 1);
    }
    // A single row has no room for a bar to move in.
    let bar = area.width >= MIN_SCROLLBAR_WIDTH
        && area.height > 1
        && list.height() > usize::from(area.height);
    let [rows, _] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(bar.into())]).areas(area);
    let aligned = shown.badges == PickerBadgePlacement::Column
        || shown.items.iter().any(|item| item.preview.is_some());
    // Alone in the box, the rows have room for a column and a preview.
    let width_mode = if aligned && !shown.has_detail {
        RowWidthMode::AlignedColumn(label_column_width(shown.items, area.width.into()))
    } else {
        RowWidthMode::FillPane
    };
    let layout = RowLayout {
        width: rows.width.into(),
        width_mode,
        show_badges: shown.badges != PickerBadgePlacement::Detail,
        show_preview: width_mode != RowWidthMode::FillPane,
        fill: LineFill::PadToWidth,
    };
    let selected = items.iter().position(|(index, _)| *index == shown.selected);
    let viewport = list.viewport(rows, &mut view.list, selected, /*extra*/ 0);
    let hover = RowFill {
        style: Style::new().add_modifier(Modifier::BOLD),
        ..RowFill::default()
    };
    for at in viewport.items.clone() {
        let (index, item) = items[at];
        let is_selected = selected == Some(at);
        let item = Item {
            heading: heading(at).map(|section| section_header_line(section, layout)),
            lines: vec![item_line(item, is_selected, layout)],
            selected: is_selected.then(RowFill::default),
            hover: pointer.map(|at| (at, hover)),
        };
        let target = Some((&mut view.clicks, Click::Row(index)));
        viewport.item(frame, list.start(at), item, target);
    }
    if area.width >= MIN_SCROLLBAR_WIDTH {
        pane.bar(frame, rows, &mut view.list);
    }
}

/// The rows a detail has, and those of them in sight.
struct DetailLines {
    total: usize,
    visible: std::ops::Range<usize>,
}

/// The last column stays free for the scrollbar, so that the text doesn't
/// wrap again when one appears.
fn draw_detail(
    frame: &mut Frame<'_>,
    pane: &Pane,
    shown: &Shown<'_>,
    view: &mut PickerView,
) -> DetailLines {
    let area = pane.body;
    view.clicks.push(area, Click::Pane(OverlayFocus::Detail));
    let badge = (shown.badges == PickerBadgePlacement::Detail)
        .then(|| shown.items.get(shown.selected)?.badge.as_ref())
        .flatten()
        .filter(|_| shown.matching.contains(&shown.selected));
    let wrapped = view.wrapped.as_ref();
    if wrapped.is_none_or(|(detail, of)| detail.as_ref() != shown.detail || of.as_ref() != badge) {
        view.wrapped = Some((shown.detail.cloned(), badge.cloned()));
        view.detail.changed();
    }
    let [text, _] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
    let width = usize::from(text.width).max(1);
    view.detail.wrap(width, Theme::generation(), |width| {
        let mut lines = Vec::new();
        if let Some(badge) = badge {
            lines.extend([badge_line(badge, width), Line::default()]);
        }
        match shown.detail {
            Some(detail) => lines.extend(detail_lines(detail, width)),
            None => lines.push(Line::default()),
        }
        lines
    });
    let visible = view.detail.draw(frame, &pane.at(text), /*reveal*/ None);
    DetailLines {
        total: view.detail.height(),
        visible,
    }
}

fn badge_line(badge: &PickerBadge, width: usize) -> Line<'static> {
    let label = "Status  ";
    let style = picker_badge_style(badge.tone);
    let room = width.saturating_sub(display_width(label));
    if room == 0 {
        return Line::styled(truncate_one_line(&badge.text, width), style);
    }
    Line::from(vec![
        Span::styled(label, Theme::dim()),
        Span::styled(truncate_one_line(&badge.text, room), style),
    ])
}

/// As much as fits of: every key, the place in the list, and the lines of the
/// detail in sight. The picker's own keys go last.
fn footer_text(shown: &Shown<'_>, detail: Option<DetailLines>, width: usize) -> String {
    let pane_keys = detail.as_ref().map_or("", |_| "←/→ pane");
    let list_keys = shown
        .labels
        .map_or("↑↓ items", |labels| &labels.nav_keys_hint);
    let keys = [
        list_keys,
        pane_keys,
        "PgUp/PgDn",
        shown.hints,
        &shown.position,
    ];
    let (mut lines, mut more) = (String::new(), "");
    if let Some(DetailLines { total, visible }) = detail {
        if visible.end < total {
            more = "↓ more";
        } else if visible.start > 0 {
            more = "↑ more";
        }
        lines = format!(
            "lines {}-{} of {total} {more}",
            visible.start + 1,
            visible.end
        );
    }
    let text = |parts: &[&str]| {
        let parts = parts.iter().copied().filter(|part| !part.is_empty());
        format!(" {}", join_footer_parts(parts))
    };
    let all = text(&keys);
    [
        text(&[&keys[..], &[lines.trim_end()]].concat()),
        text(&[&keys[..], &[more]].concat()),
        all.clone(),
        text(&[shown.hints]),
    ]
    .into_iter()
    .find(|text| display_width(text) <= width)
    .unwrap_or_else(|| truncate_one_line(&all, width))
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
