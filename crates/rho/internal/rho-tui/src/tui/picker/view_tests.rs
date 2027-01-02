use crossterm::event::{MouseButton, MouseEventKind};
use pretty_assertions::assert_eq;
use ratatui::layout::Position;

use super::{
    super::{
        boxed::tests::{find, screen},
        PickerAction, PickerBadge, PickerBadgePlacement, PickerBadgeTone, PickerItem, PickerLayout,
        UiPicker,
    },
    OverlayChrome, OverlayShape,
};

fn agents(detail: &str) -> UiPicker {
    let item = |name: &str, detail: &str| PickerItem {
        detail: Some(detail.into()),
        badge: Some(PickerBadge {
            text: "internal".into(),
            tone: PickerBadgeTone::Internal,
        }),
        ..PickerItem::new(name.into(), name.into())
    };
    UiPicker::new(
        "Loaded agents",
        vec![item("explorer", detail), item("worker", "does work")],
        PickerAction::ViewAgent,
    )
    .with_layout(PickerLayout::Overlay)
    .with_overlay_chrome(OverlayChrome {
        nav_label: " AGENTS".into(),
        detail_label: Some(" DETAILS".into()),
        nav_keys_hint: "↑↓ agents".into(),
    })
}

fn drawn(picker: &mut UiPicker, width: u16, height: u16) -> String {
    let rows = screen(picker, width, height);
    let rows = rows.iter().map(|row| row.trim_end());
    rows.filter(|row| !row.is_empty())
        .map(|row| format!("\n{row}"))
        .collect()
}

// Covers: a box with its two panes side by side, its lines joined, and as low
// as its content allows.
// Owner: picker box
#[test]
fn wide_boxes_show_the_rows_beside_the_detail() {
    assert_eq!(
        drawn(&mut agents("finds things"), 80, 40),
        "
    ┌ Loaded agents ───────────────────────────────────────────────────────┐
    │ Search  >                                                            │
    ├──────────────────────┬───────────────────────────────────────────────┤
    │ AGENTS               │  DETAILS                                      │
    │→ explorer   internal │ finds things                                  │
    │  worker     internal │                                               │
    │                      │                                               │
    │                      │                                               │
    │                      │                                               │
    │                      │                                               │
    │                      │                                               │
    │                      │                                               │
    │                      │                                               │
    │                      │                                               │
    │                      │                                               │
    │                      │                                               │
    ├──────────────────────┴───────────────────────────────────────────────┤
    │ ↑↓ agents · ←/→ pane · PgUp/PgDn · Enter/Esc close · 1/2             │
    └──────────────────────────────────────────────────────────────────────┘"
    );
}

// Covers: narrow boxes put the detail over the rows, and both stay in sight.
// Owner: picker box
#[test]
fn narrow_boxes_stack_the_detail_over_the_rows() {
    let rows = screen(&mut agents("finds things"), 50, 30);
    let (label, detail) = (find(&rows, "DETAILS"), find(&rows, "finds things"));
    let row = find(&rows, "→ explorer");
    assert!(label.y < detail.y && detail.y < row.y, "{rows:#?}");
    let between = &rows[usize::from(detail.y)..usize::from(row.y)];
    assert!(between.iter().any(|row| row.contains("├──")), "{rows:#?}");
}

// Covers: an area too small for the whole box draws what fits, and keeps the
// selected row for as long as any row fits.
// Owner: picker box
#[test]
fn any_size_draws() {
    for width in [1, 2, 3, 8, 24, 61, 80] {
        for height in 1..20 {
            for placement in [
                PickerBadgePlacement::Navigation,
                PickerBadgePlacement::Detail,
            ] {
                let mut picker = agents("finds things").with_badge_placement(placement);
                let rows = screen(&mut picker, width, height);
                if width >= 24 && height >= 12 {
                    find(&rows, "→ expl");
                }
            }
        }
    }
}

// Covers: with two rows for both, the detail and the list get one each, and the
// list's takes clicks up to its right edge, where no scrollbar fits.
// Owner: picker box
#[test]
fn two_rows_show_the_detail_and_a_row() {
    let mut picker = agents("finds things");
    picker.select_next();
    let rows = screen(&mut picker, 50, 11);
    let (detail, row) = (find(&rows, "does work"), find(&rows, "→ worker"));
    assert_eq!(row.y, detail.y + 1, "{rows:#?}");
    let edge = rows[usize::from(row.y)].trim_end().chars().count() as u16 - 2;
    let press = MouseEventKind::Down(MouseButton::Left);
    assert_eq!(picker.point(press, Position::new(edge, row.y)), Some(1));
}

// Covers: a document gets the full height and wider rows, whatever their
// number.
// Owner: picker box
#[test]
fn viewers_fill_the_height() {
    let height = |picker: &mut UiPicker| {
        let rows = screen(picker, 160, 40);
        find(&rows, "└").y - find(&rows, "┌").y + 1
    };
    assert_eq!(height(&mut agents("short")), 19);
    let mut viewer = agents("short").with_overlay_shape(OverlayShape::Viewer);
    assert_eq!(height(&mut viewer), 34);
}

// Covers: a search that finds nothing says why, instead of an empty pane.
// Owner: picker box
#[test]
fn no_matches_says_so() {
    let mut picker = agents("finds things");
    for (filter, text) in [("zzzz", "no matches"), ("(", "invalid regex")] {
        picker.filter = filter.into();
        find(&screen(&mut picker, 80, 20), text);
    }
}

// Covers: a detail that changes in place, with the same row selected, shows
// its new text, and the footer names the lines in sight.
// Owner: picker box
#[test]
fn the_detail_follows_its_item() {
    let long = (0..40)
        .map(|at| format!("line {at:02}\n"))
        .collect::<String>();
    let mut picker = agents("before");
    find(&screen(&mut picker, 120, 24), "before");
    picker.items[0].detail = Some(long.as_str().into());
    let rows = screen(&mut picker, 120, 24);
    find(&rows, "line 00");
    find(&rows, "lines 1-12 of");
    find(&rows, "↓ more");
}

// Covers: where not all keys fit, the picker's own are the ones that stay.
// Owner: picker box
#[test]
fn a_narrow_footer_keeps_the_pickers_own_keys() {
    let rows = screen(&mut agents("finds things"), 44, 30);
    let footer = &rows[usize::from(find(&rows, "Enter/Esc close").y)];
    assert!(!footer.contains("PgUp"), "{footer}");
}
