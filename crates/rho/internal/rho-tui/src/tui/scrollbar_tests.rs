use super::*;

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

// Covers: a bar must not keep the bold, diff background or selection of the
// cells it is drawn over
// Owner: scrollbar styles
#[test]
fn nothing_shows_through_the_scrollbar() {
    use ratatui::{buffer::Cell, style::Color};

    let below = Style::default()
        .fg(Color::Green)
        .bg(Color::Rgb(20, 40, 20))
        .add_modifier(Modifier::BOLD | Modifier::REVERSED);
    let look = Theme::scrollbar();
    for style in [look.thumb, look.lit, look.track] {
        let (mut dirty, mut clean) = (Cell::EMPTY, Cell::EMPTY);
        dirty.set_style(below).set_style(style);
        clean.set_style(style);
        assert_eq!(dirty, clean);
    }
}
