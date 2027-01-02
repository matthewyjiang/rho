use std::time::{Duration, Instant};

use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use pretty_assertions::assert_eq;

use super::{
    super::{
        boxed::tests::{find, screen},
        PickerAction, PickerItem, PickerLayout, UiPicker,
    },
    apply_mouse,
};
use crate::tui::click_sequence::ClickSequence;

// Covers: outside a chat, one click selects, a second one on the same row in
// time submits like Enter, and a slow one or one on another row only selects.
// Owner: standalone picker clicks
#[test]
fn a_double_click_submits() {
    let items = (0..60)
        .map(|at| PickerItem::new(format!("model {at:02}"), format!("value {at:02}")))
        .collect();
    let mut picker =
        UiPicker::new("models", items, PickerAction::Config).with_layout(PickerLayout::Overlay);
    let mut clicks = ClickSequence::default();
    let start = Instant::now();
    let rows = screen(&mut picker, 80, 24);
    let (two, three) = (find(&rows, "model 02"), find(&rows, "model 03"));
    // (cell, milliseconds, submits, selected)
    for (at, offset, submits, selected) in [
        (two, 0, false, 2),
        (two, 900, false, 2),
        (three, 1_000, false, 3),
        (three, 1_200, true, 3),
        // That was a pair; a third press starts over.
        (three, 1_300, false, 3),
    ] {
        let press = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: at.x,
            row: at.y,
            modifiers: KeyModifiers::NONE,
        };
        let now = start + Duration::from_millis(offset);
        let submitted = apply_mouse(&mut picker, press, now, &mut clicks);
        assert_eq!(
            (submitted, picker.selected),
            (submits, selected),
            "{offset}ms"
        );
    }
}
