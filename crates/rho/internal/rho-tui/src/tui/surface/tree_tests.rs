use pretty_assertions::assert_eq;
use rho_sdk::ToolCallId;
use serde_json::json;

use super::*;
use crate::tui::surface::store::SurfaceStore;

/// The surface these `components` make.
fn tree(components: serde_json::Value) -> SurfaceTree {
    let mut store = SurfaceStore::default();
    let call = ToolCallId::from_string("call").unwrap();
    let messages = [
        json!({"version": "1.0", "createSurface": {
            "surfaceId": "s",
            "catalogId": rho_a2ui::Catalog::basic().id(),
        }}),
        json!({"version": "1.0", "updateComponents": {
            "surfaceId": "s",
            "components": components,
        }}),
    ];
    assert!(store.apply(&call, "s", &messages));
    store.tree("s").expect("the surface has a root")
}

/// What the keyboard reaches on the surface these `components` make.
fn controls(components: serde_json::Value) -> Vec<(String, Control)> {
    tree(components)
        .focusables
        .into_iter()
        .map(|focusable| (focusable.target.component, focusable.control))
        .collect()
}

fn pointer(path: &str) -> Pointer {
    Pointer::parse(path).unwrap()
}

// Covers: Tab must visit controls in the order they are drawn, one stop per
// choice, and must skip an input with nowhere to keep what the user enters.
// Owner: pure model
#[test]
fn keyboard_reaches_bound_controls_in_drawing_order() {
    let reached = controls(json!([
        {"id": "root", "component": "Column", "children": ["name", "fixed", "plan", "go"]},
        {"id": "name", "component": "TextField", "label": "Name", "value": {"@path": "/name"}},
        {"id": "fixed", "component": "TextField", "label": "Fixed", "value": "literal"},
        {"id": "plan", "component": "ChoicePicker", "value": {"@path": "/plan"}, "options": [
            {"label": "Free", "value": "free"},
            {"label": "Pro", "value": "pro"},
        ]},
        {"id": "go", "component": "Button", "child": "label", "action": {"event": {"name": "go"}}},
        {"id": "label", "component": "Text", "text": "Go"},
    ]));
    let choice = |value: &str| Control::Choice {
        binding: pointer("/plan"),
        value: value.to_owned(),
        multiple: false,
    };
    let go = Action::from_json(&json!({"event": {"name": "go"}})).unwrap();
    assert_eq!(
        reached,
        vec![
            (
                "name".to_owned(),
                Control::Field {
                    binding: pointer("/name"),
                    kind: FieldKind::Short,
                },
            ),
            ("plan".to_owned(), choice("free")),
            ("plan".to_owned(), choice("pro")),
            (
                "go".to_owned(),
                Control::Button(Button::Ready {
                    action: Box::new(go),
                    group: Target {
                        component: "root".to_owned(),
                        scope: Scope::root()
                    },
                })
            ),
        ]
    );
}

// Covers: only the required check of an empty field is a quiet hint. A check
// that passes, or another that fails with the same words, must not make the
// field show the wrong one as an error.
// Owner: pure model
#[test]
fn required_check_is_known_among_mixed_checks() {
    let check = |function: &str, args: serde_json::Value| {
        json!({
            "condition": {"@call": function, "args": args},
            "message": "Enter an email",
        })
    };
    let value = json!({"@path": "/email"});
    let built = tree(json!([
        {"id": "root", "component": "TextField", "label": "Email", "value": value, "checks": [
            check("email", json!({"value": value})),
            check("length", json!({"value": value, "max": 80})),
            check("required", json!({"value": value})),
        ]},
    ]));
    let Node::Field { failures, .. } = built.root else {
        panic!("a text field draws as a field");
    };
    let failure = |required| Failure {
        required,
        message: "Enter an email".to_owned(),
        blocks: true,
    };
    assert_eq!(
        failures,
        [failure(/*required*/ None), failure(Some(pointer("/email")))]
    );
}
