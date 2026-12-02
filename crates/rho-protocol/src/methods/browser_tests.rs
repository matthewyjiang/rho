use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::*;

// Covers: the wire form of what a client sends to drive a browser (the
// `type` tag, snake_case names, and a move's button, clicks and modifiers
// left out when unused) round-trips, which a client builds by name.
// Owner: protocol wire contract.
#[test]
fn every_browser_input_round_trips_through_its_wire_form() {
    let session = || SessionId::new("s");
    let input = |input| BrowserInputParams::new(session(), "tab-1", input);
    let cases: [(BrowserInputParams, Value); 5] = [
        (
            input(BrowserInput::Mouse {
                action: BrowserMouseAction::Moved,
                x: 10.5,
                y: 20.0,
                button: None,
                clicks: 0,
                modifiers: BrowserModifiers::NONE,
            }),
            json!({"session": "s", "tab": "tab-1", "input":
                {"type": "mouse", "action": "moved", "x": 10.5, "y": 20.0}}),
        ),
        (
            input(BrowserInput::Mouse {
                action: BrowserMouseAction::Pressed,
                x: 1.0,
                y: 2.0,
                button: Some(BrowserMouseButton::Left),
                clicks: 2,
                modifiers: BrowserModifiers::NONE.with_shift(),
            }),
            json!({"session": "s", "tab": "tab-1", "input": {
                "type": "mouse", "action": "pressed", "x": 1.0, "y": 2.0,
                "button": "left", "clicks": 2, "modifiers": {"shift": true},
            }}),
        ),
        (
            input(BrowserInput::Wheel {
                x: 1.0,
                y: 2.0,
                dx: 0.0,
                dy: -120.0,
                modifiers: BrowserModifiers::NONE,
            }),
            json!({"session": "s", "tab": "tab-1", "input":
                {"type": "wheel", "x": 1.0, "y": 2.0, "dx": 0.0, "dy": -120.0}}),
        ),
        (
            input(BrowserInput::Key {
                action: BrowserKeyAction::Down,
                key: "a".into(),
                code: Some("KeyA".into()),
                text: None,
                modifiers: BrowserModifiers::NONE.with_ctrl().with_meta(),
            }),
            json!({"session": "s", "tab": "tab-1", "input": {
                "type": "key", "action": "down", "key": "a", "code": "KeyA",
                "modifiers": {"ctrl": true, "meta": true},
            }}),
        ),
        (
            input(BrowserInput::Text {
                text: "日本".into(),
            }),
            json!({"session": "s", "tab": "tab-1", "input": {"type": "text", "text": "日本"}}),
        ),
    ];
    for (params, wire) in cases {
        assert_eq!(serde_json::to_value(&params).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<BrowserInputParams>(wire).unwrap(),
            params
        );
    }

    let navigations = [
        (
            BrowserDestination::Url {
                url: "example.com".into(),
            },
            json!({"type": "url", "url": "example.com"}),
        ),
        (BrowserDestination::Back, json!({"type": "back"})),
    ];
    for (to, wire) in navigations {
        let params = BrowserNavigateParams::new(session(), "tab-1", to);
        let wire = json!({"session": "s", "tab": "tab-1", "to": wire});
        assert_eq!(serde_json::to_value(&params).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<BrowserNavigateParams>(wire).unwrap(),
            params
        );
    }

    let tabs = [
        (BrowserTabAction::New, json!({"type": "new"})),
        (
            BrowserTabAction::Activate {
                tab: "tab-2".into(),
            },
            json!({"type": "activate", "tab": "tab-2"}),
        ),
    ];
    for (action, wire) in tabs {
        let params = BrowserTabParams::new(session(), action);
        let wire = json!({"session": "s", "action": wire});
        assert_eq!(serde_json::to_value(&params).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<BrowserTabParams>(wire).unwrap(),
            params
        );
    }
}
