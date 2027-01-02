use crossterm::event::{MouseButton, MouseEventKind};
use pretty_assertions::assert_eq;
use ratatui::{backend::TestBackend, layout::Position, Terminal};

use super::{
    super::{PickerAction, PickerItem, PickerLayout},
    UiPicker,
};

const PRESS: MouseEventKind = MouseEventKind::Down(MouseButton::Left);
const DRAG: MouseEventKind = MouseEventKind::Drag(MouseButton::Left);
const RELEASE: MouseEventKind = MouseEventKind::Up(MouseButton::Left);

/// The rows of a terminal `width` by `height` with the picker in it.
pub(in crate::tui) fn screen(picker: &mut UiPicker, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| picker.draw_box(frame, frame.area(), /*pointer*/ None))
        .unwrap();
    let cells = terminal.backend().buffer().content();
    cells
        .chunks(width.into())
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect()
}

/// The cell where `text` starts.
pub(in crate::tui) fn find(screen: &[String], text: &str) -> Position {
    screen
        .iter()
        .enumerate()
        .find_map(|(y, row)| {
            let x = row[..row.find(text)?].chars().count();
            Some(Position::new(x as u16, y as u16))
        })
        .unwrap_or_else(|| panic!("no {text:?} in {screen:#?}"))
}

fn boxed(items: Vec<PickerItem>) -> UiPicker {
    UiPicker::new("list", items, PickerAction::ViewAgent).with_layout(PickerLayout::Overlay)
}

fn rows(count: usize) -> Vec<PickerItem> {
    (0..count)
        .map(|at| PickerItem {
            section: Some("GROUP".into()),
            ..PickerItem::new(format!("row-{at:02}"), format!("row-{at:02}"))
        })
        .collect()
}

// Covers: the wheel scrolls the rows and leaves the selection, a click takes
// the row last painted and keeps the rows in place, a heading is no row, and
// the next key brings the selection back in sight.
// Owner: picker pointer policy
#[test]
fn a_click_takes_the_painted_row_after_the_wheel() {
    let mut picker = boxed(rows(60));
    let before = screen(&mut picker, 80, 24);
    assert_eq!(picker.point(PRESS, find(&before, "GROUP")), None);

    let at = find(&before, "row-04");
    picker.point(MouseEventKind::ScrollDown, at);
    assert_eq!(picker.selected, 0);
    let scrolled = screen(&mut picker, 80, 24);
    let under_pointer = 4 + crate::tui::HISTORY_MOUSE_SCROLL_LINES;
    assert_eq!(find(&scrolled, &format!("row-{under_pointer:02}")), at);

    // Not yet drawn, so the click is on what the last frame shows.
    picker.point(MouseEventKind::ScrollDown, at);
    picker.point(MouseEventKind::ScrollUp, at);
    assert_eq!(picker.point(PRESS, at), Some(under_pointer));
    let clicked = screen(&mut picker, 80, 24);
    assert_eq!(find(&clicked, &format!("→ row-{under_pointer:02}")).y, at.y);

    picker.point(MouseEventKind::ScrollDown, at);
    for _ in 0..8 {
        picker.point(MouseEventKind::ScrollDown, at);
    }
    screen(&mut picker, 80, 24);
    picker.select_next();
    find(&screen(&mut picker, 80, 24), "→ row-");
}

// Covers: back at the first row with the keys, its heading shows again.
// Owner: picker box
#[test]
fn the_first_heading_comes_back_with_the_first_row() {
    let mut picker = boxed(rows(60));
    picker.select_last_match();
    let end = screen(&mut picker, 80, 24);
    assert!(!end.iter().any(|row| row.contains("GROUP")));
    picker.select_first_match();
    find(&screen(&mut picker, 80, 24), "GROUP");
}

// Covers: both scrollbars take presses and drags rather than passing them to
// the pane below, and the one pressed gets the keys.
// Owner: picker pointer policy
#[test]
fn each_pane_scrolls_by_its_bar() {
    let detail = (0..80)
        .map(|at| format!("line {at:02}\n"))
        .collect::<String>();
    let mut items = rows(60);
    items[0].detail = Some(detail.as_str().into());
    let mut picker = boxed(items);
    for (pane, first, last) in [
        ("list", "row-00", "row-59"),
        ("detail", "line 00", "line 79"),
    ] {
        let top = screen(&mut picker, 120, 40);
        let row = &top[usize::from(find(&top, first).y)];
        let from = find(&top, first).x as usize;
        let column = row.chars().skip(from).position(|cell| "█│".contains(cell));
        let column = (from + column.expect(pane)) as u16;
        let track: Vec<u16> = (0..40)
            .filter(|&y| "█│".contains(top[usize::from(y)].chars().nth(column.into()).unwrap()))
            .collect();
        let bottom = Position::new(column, *track.last().unwrap());
        assert_eq!(picker.point(PRESS, bottom), None, "{pane}");
        assert_eq!(picker.detail_pane_focused(), pane == "detail");
        find(&screen(&mut picker, 120, 40), last);
        picker.point(DRAG, Position::new(column, 0));
        find(&screen(&mut picker, 120, 40), first);
        picker.point(RELEASE, bottom);
        picker.point(DRAG, bottom);
        find(&screen(&mut picker, 120, 40), first);
    }
    assert_eq!(picker.selected, 0);
}
