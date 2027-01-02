use super::*;

// Covers: resizing must never hide the focused dock or leave two overlapping
// pointer targets. Owner: window layout, before any view draws.
#[test]
fn docks_yield_to_the_focused_view() {
    let mut window = Window::new(());
    window.left = Some(());
    window.right = Some(());
    for (width, focus, expected) in [
        (148, Focus::Main, (34, 62, 50)),
        (100, Focus::Right, (0, 54, 44)),
        (100, Focus::Main, (0, 54, 44)),
        (100, Focus::Left, (34, 64, 0)),
        (80, Focus::Left, (80, 80, 0)),
        (80, Focus::Right, (0, 80, 80)),
        (80, Focus::Main, (0, 80, 0)),
    ] {
        window.focus = focus;
        let cols = window.columns(Rect::new(3, 1, width, 37));
        assert_eq!(
            (cols.left.width, cols.main.width, cols.right.width),
            expected
        );
        assert_eq!(cols.covers_main(), width == 80 && focus != Focus::Main);
    }
}

// Covers: crossing the opposite divider cannot resize it or rewrap the chat
// during a drag, and a drag that leaves a panel stays the panel's. Owner: window pointer capture.
#[test]
fn drag_changes_only_the_grabbed_width_on_release() {
    let mut window = Window::new(());
    window.left = Some(());
    window.right = Some(());
    let area = Rect::new(0, 0, 148, 37);
    let before = window.columns(area);
    let button = MouseButton::Left;
    for edge in [before.left.x, before.right.right() - 1] {
        window.route(&before, MouseEventKind::Down(button), before.main.x);
        for kind in [MouseEventKind::Drag(button), MouseEventKind::Up(button)] {
            assert_eq!(window.route(&before, kind, edge), Route::Main);
        }
    }
    for (x, side) in [(0, Side::Left), (147, Side::Right)] {
        window.route(&before, MouseEventKind::Down(button), x);
        for kind in [MouseEventKind::Drag(button), MouseEventKind::Up(button)] {
            assert_eq!(
                window.route(&before, kind, before.main.x),
                Route::Side(side)
            );
        }
    }
    assert_eq!(
        window.route(&before, MouseEventKind::Down(button), 98),
        Route::Handled
    );
    assert_eq!(
        window.route(&before, MouseEventKind::Drag(button), 33),
        Route::Handled
    );
    assert_eq!(window.columns(area).main, before.main);
    assert_eq!(
        window.route(&before, MouseEventKind::Up(button), 33),
        Route::Handled
    );
    let after = window.columns(area);
    assert_eq!(after.left, before.left);
    assert_eq!(after.right, Rect::new(90, 0, 58, 37));
}
