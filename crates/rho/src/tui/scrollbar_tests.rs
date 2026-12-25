use ratatui::layout::Rect;

use super::*;

#[test]
fn hides_when_history_fits_viewport() {
    assert_eq!(HistoryScrollbar::new(Rect::new(0, 0, 40, 10), 10, 0), None);
    assert_eq!(HistoryScrollbar::new(Rect::new(0, 0, 40, 1), 20, 0), None);
}

#[test]
fn anchors_to_history_right_edge() {
    let scrollbar = HistoryScrollbar::new(Rect::new(2, 3, 40, 10), 20, 5).unwrap();

    assert_eq!(scrollbar.rect, Rect::new(41, 3, 1, 10));
    assert!(scrollbar.contains(41, 3));
    assert!(scrollbar.contains(41, 12));
    assert!(!scrollbar.contains(40, 3));
    assert!(!scrollbar.contains(41, 13));
}

#[test]
fn maps_pointer_rows_to_scroll_positions() {
    let scrollbar = HistoryScrollbar::new(Rect::new(0, 0, 40, 10), 100, 0).unwrap();
    let drag = HistoryScrollbarDrag::Track {
        thumb_grab_offset: 0,
    };

    assert_eq!(scrollbar.top_line_for_pointer(0, drag), 0);
    assert_eq!(scrollbar.top_line_for_pointer(5, drag), 50);
    assert_eq!(scrollbar.top_line_for_pointer(9, drag), 90);
    // A press on the track (off the thumb) centers the thumb on the pointer.
    assert_eq!(scrollbar.begin_drag(9), drag);
}

#[test]
fn dragging_thumb_does_not_jump_on_mouse_down() {
    let scrollbar = HistoryScrollbar::new(Rect::new(0, 0, 40, 10), 100, 45).unwrap();
    let drag = scrollbar.begin_drag(5);

    assert_eq!(
        drag,
        HistoryScrollbarDrag::Thumb {
            thumb_grab_offset: 0,
            start_row: 5,
            start_top_line: 45,
        }
    );
    assert_eq!(scrollbar.top_line_for_pointer(5, drag), 45);
    assert_eq!(scrollbar.top_line_for_pointer(6, drag), 60);
}

#[test]
fn bottom_position_uses_bottom_scroll_state() {
    assert_eq!(
        scroll_state_for_top_line(100, 10, 90),
        HistoryScroll::Bottom
    );
    assert_eq!(
        scroll_state_for_top_line(100, 10, 200),
        HistoryScroll::Bottom
    );
    assert_eq!(
        scroll_state_for_top_line(100, 10, 89),
        HistoryScroll::Manual { top_line: 89 }
    );
}

#[test]
fn scroll_chrome_scroll_by_clamps_to_bottom_without_auto_reveal() {
    use std::time::{Duration, Instant};

    let mut chrome = HistoryScrollChrome::default();
    let now = Instant::now();
    chrome.scroll_by(100, 10, -5);
    assert_eq!(chrome.scroll(), HistoryScroll::Manual { top_line: 85 });
    assert!(!chrome.should_render(now));
    chrome.reveal(now, Duration::from_millis(1200));
    assert!(chrome.should_render(now));

    chrome.scroll_by(100, 10, 20);
    assert_eq!(chrome.scroll(), HistoryScroll::Bottom);
    assert!(!chrome.should_render(now));
}

// Covers: overlay paint must not keep tool-card BOLD/wash from the row underneath
// Owner: tui scrollbar overlay paint
#[test]
fn overlay_track_style_drops_tool_card_row_styles() {
    use ratatui::buffer::Cell;
    use ratatui::style::{Color, Modifier, Style};

    let thumb = ScrollbarThumb { top: 0, height: 1 };
    let leftover = Style::default()
        .fg(Color::Green)
        .bg(Color::Rgb(20, 40, 20))
        .add_modifier(Modifier::BOLD | Modifier::REVERSED);

    for row in [0, 2] {
        let (_, style) = track_cell(thumb, row, Theme::accent());
        let mut dirty = Cell::EMPTY;
        dirty.set_style(leftover);
        dirty.set_style(style);
        let mut clean = Cell::EMPTY;
        clean.set_style(style);
        assert_eq!(dirty.fg, clean.fg, "row={row}");
        assert_eq!(dirty.bg, clean.bg, "row={row}");
        assert_eq!(dirty.modifier, clean.modifier, "row={row}");
        assert_ne!(dirty.bg, Color::Rgb(20, 40, 20), "row={row}");
        assert!(!dirty.modifier.contains(Modifier::BOLD), "row={row}");
        assert!(!dirty.modifier.contains(Modifier::REVERSED), "row={row}");
    }
}

// Covers: a focused search hit on the last screenful must not follow rows
// appended below it, nor resume following when the viewport grows (leaving
// bottom-follow drops the activity inset), yet content that shrinks under the
// pin still returns to the bottom.
// Owner: history scroll state
#[test]
fn held_last_screenful_survives_clamp_until_content_shrinks_under_it() {
    let mut chrome = HistoryScrollChrome::default();
    chrome.hold_top_line(100, 10, 95);
    assert_eq!(chrome.scroll(), HistoryScroll::Manual { top_line: 90 });

    chrome.clamp(100, 10);
    chrome.clamp(130, 10);
    assert_eq!(chrome.scroll(), HistoryScroll::Manual { top_line: 90 });

    chrome.clamp(130, 45);
    assert_eq!(chrome.scroll(), HistoryScroll::Manual { top_line: 85 });

    chrome.clamp(100, 45);
    assert_eq!(chrome.scroll(), HistoryScroll::Bottom);
}
