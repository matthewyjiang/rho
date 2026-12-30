use super::{command, Command};
use pretty_assertions::assert_eq;
use rho_browser::cdp::input::MouseButton;
use rho_browser::cdp::Command as _;
use rho_protocol::{
    BrowserInput, BrowserKeyAction, BrowserModifiers, BrowserMouseAction, BrowserMouseButton,
};
use serde_json::{json, Value};

fn mouse(
    action: BrowserMouseAction,
    button: Option<BrowserMouseButton>,
    clicks: u32,
) -> BrowserInput {
    BrowserInput::Mouse {
        action,
        x: 10.0,
        y: 20.0,
        button,
        clicks,
        modifiers: BrowserModifiers::NONE,
    }
}

fn key(
    action: BrowserKeyAction,
    key: &str,
    text: Option<&str>,
    modifiers: BrowserModifiers,
) -> BrowserInput {
    BrowserInput::Key {
        action,
        key: key.into(),
        code: Some(format!("Key{}", key.to_uppercase())),
        text: text.map(str::to_owned),
        modifiers,
    }
}

/// The CDP method and params `command` sends.
fn sent(command: Command) -> (&'static str, Value) {
    match command {
        Command::Mouse(event) => (
            rho_browser::cdp::input::DispatchMouseEvent::METHOD,
            serde_json::to_value(event).unwrap(),
        ),
        Command::Key(event) => (
            rho_browser::cdp::input::DispatchKeyEvent::METHOD,
            serde_json::to_value(super::keys::dispatch(event)).unwrap(),
        ),
        Command::Text(event) => (
            rho_browser::cdp::input::InsertText::METHOD,
            serde_json::to_value(event).unwrap(),
        ),
    }
}

// Covers: a person's input reaches the tab as the browser's input events
// want it: a move while a button is held drags, a press counts at least one
// click, the wheel scrolls by its deltas, a key types its text only with no
// modifier but shift held and carries its legacy key code so Enter and
// Backspace act, and composed text is inserted. Otherwise drags select
// nothing, shortcuts type letters, or editing keys do nothing.
// Owner: person driving input mapping
#[test]
fn a_persons_input_becomes_the_browsers_input_events() {
    let mouse_event = "Input.dispatchMouseEvent";
    let key_event = "Input.dispatchKeyEvent";
    let cases = [
        (
            "a press",
            mouse(
                BrowserMouseAction::Pressed,
                Some(BrowserMouseButton::Left),
                0,
            ),
            None,
            (
                mouse_event,
                json!({"type": "mousePressed", "x": 10.0, "y": 20.0, "button": "left", "clickCount": 1}),
            ),
        ),
        (
            "a move while held drags",
            mouse(BrowserMouseAction::Moved, None, 0),
            Some(MouseButton::Left),
            (
                mouse_event,
                json!({"type": "mouseMoved", "x": 10.0, "y": 20.0, "button": "left"}),
            ),
        ),
        (
            "a release",
            mouse(
                BrowserMouseAction::Released,
                Some(BrowserMouseButton::Left),
                2,
            ),
            Some(MouseButton::Left),
            (
                mouse_event,
                json!({"type": "mouseReleased", "x": 10.0, "y": 20.0, "button": "left", "clickCount": 2}),
            ),
        ),
        (
            "the wheel",
            BrowserInput::Wheel {
                x: 1.0,
                y: 2.0,
                dx: 0.0,
                dy: 120.0,
                modifiers: BrowserModifiers::NONE,
            },
            None,
            (
                mouse_event,
                json!({"type": "mouseWheel", "x": 1.0, "y": 2.0, "deltaX": 0.0, "deltaY": 120.0}),
            ),
        ),
        (
            "a key that types",
            key(
                BrowserKeyAction::Down,
                "a",
                Some("a"),
                BrowserModifiers::NONE.with_shift(),
            ),
            None,
            (
                key_event,
                json!({"type": "keyDown", "key": "a", "code": "KeyA", "text": "a", "windowsVirtualKeyCode": 65, "modifiers": 8}),
            ),
        ),
        (
            "a shortcut types nothing",
            key(
                BrowserKeyAction::Down,
                "a",
                Some("a"),
                BrowserModifiers::NONE.with_ctrl(),
            ),
            None,
            (
                key_event,
                json!({"type": "rawKeyDown", "key": "a", "code": "KeyA", "windowsVirtualKeyCode": 65, "modifiers": 2}),
            ),
        ),
        #[cfg(target_os = "macos")]
        (
            "Command+A selects all even without a physical key code",
            BrowserInput::Key {
                action: BrowserKeyAction::Down,
                key: "a".into(),
                code: None,
                text: None,
                modifiers: BrowserModifiers::NONE.with_meta(),
            },
            None,
            (
                key_event,
                json!({"type": "rawKeyDown", "key": "a", "windowsVirtualKeyCode": 65, "modifiers": 4, "commands": ["selectAll"]}),
            ),
        ),
        (
            "an editing key carries its key code",
            key(BrowserKeyAction::Up, "Enter", None, BrowserModifiers::NONE),
            None,
            (
                key_event,
                json!({"type": "keyUp", "key": "Enter", "code": "KeyENTER", "windowsVirtualKeyCode": 13}),
            ),
        ),
        (
            "composed text",
            BrowserInput::Text {
                text: "日本".into(),
            },
            None,
            ("Input.insertText", json!({"text": "日本"})),
        ),
    ];
    for (case, input, held, expected) in cases {
        assert_eq!(sent(command(input, held)), expected, "{case}");
    }
}
