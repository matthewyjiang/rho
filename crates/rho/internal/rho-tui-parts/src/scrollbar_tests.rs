use super::*;
use crate::Scroll;

#[test]
fn no_bar_when_all_rows_fit_or_there_is_no_track() {
    assert_eq!(Scrollbar::new(Rect::new(0, 0, 40, 10), 10, 0), None);
    assert_eq!(Scrollbar::new(Rect::new(0, 0, 40, 1), 20, 0), None);
}

#[test]
fn the_bar_is_the_last_column_only() {
    let bar = Scrollbar::new(Rect::new(2, 3, 40, 10), 20, 5).unwrap();

    for (x, y, on) in [
        (41, 3, true),
        (41, 12, true),
        (40, 3, false),
        (41, 13, false),
    ] {
        assert_eq!(bar.contains(Position::new(x, y)), on, "{x},{y}");
    }
}

#[test]
fn a_press_beside_the_thumb_centers_it_on_the_pointer() {
    let bar = Scrollbar::new(Rect::new(0, 0, 40, 10), 100, 0).unwrap();
    let grab = Grab::Track { offset: 0 };

    assert_eq!(bar.grab(9), grab);
    for (row, top) in [(0, 0), (5, 50), (9, 90)] {
        assert_eq!(bar.top_at(row, grab), top, "{row}");
    }
}

#[test]
fn a_press_on_the_thumb_moves_nothing_until_it_is_dragged() {
    let mut scroll = Scroll::default();
    scroll.by(45);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 10)).unwrap();
    terminal
        .draw(|frame| {
            scroll.visible(100, 10, None);
            scroll.bar(frame, frame.area(), &BarLook::default(), None);
        })
        .unwrap();

    assert!(!scroll.press(Position::new(38, 5)));
    assert!(scroll.press(Position::new(39, 5)));
    assert_eq!(scroll.visible(100, 10, None).start, 45);
    // Off the bar's column the pointer still holds it.
    assert!(scroll.drag(Position::new(3, 6)));
    assert_eq!(scroll.visible(100, 10, None).start, 60);
    assert!(scroll.release());
    assert!(!scroll.drag(Position::new(39, 9)));
    assert_eq!(scroll.visible(100, 10, None).start, 60);
}
