use super::*;
use pretty_assertions::assert_eq;

fn key(kind: KeyEventKind, key: &str, code: &str) -> DispatchKeyEvent {
    DispatchKeyEvent {
        kind,
        key: key.into(),
        code: Some(code.into()),
        text: None,
        windows_virtual_key_code: None,
        modifiers: Modifiers::NONE,
        commands: Vec::new(),
    }
}

// Covers: a key held down repeats, and its value changes when shift is let go
// before it, yet it is one key: released by the person, it is not held, and
// held, it is released once. Otherwise the end of a turn sends releases the
// page already had, or none for a key it still has down.
// Owner: person driving the session's tabs
#[test]
fn a_key_is_held_until_its_place_on_the_keyboard_is_released() {
    use KeyEventKind::{KeyDown, KeyUp, RawKeyDown};
    let mut holding = Holding::default();
    for event in [
        key(RawKeyDown, "Shift", "ShiftLeft"),
        key(KeyDown, "A", "KeyA"),
        key(KeyDown, "W", "KeyW"),
        key(KeyDown, "W", "KeyW"),
        key(KeyUp, "Shift", "ShiftLeft"),
        key(KeyUp, "a", "KeyA"),
        key(KeyDown, " ", "Space"),
    ] {
        holding.key(&event);
    }
    let released: Vec<_> = holding
        .key_releases()
        .map(|event| (event.kind, event.key, event.code.unwrap_or_default()))
        .collect();
    assert_eq!(
        released,
        [
            (KeyUp, "Unidentified".to_owned(), "Space".to_owned()),
            (KeyUp, "W".to_owned(), "KeyW".to_owned()),
        ]
    );
}
