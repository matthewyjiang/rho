use pretty_assertions::assert_eq;
use rho_sdk::ToolCallId;
use serde_json::{json, Value};

use super::*;

fn call(id: &str) -> ToolCallId {
    ToolCallId::from_string(id).unwrap()
}

fn text(text: &str) -> Value {
    json!({"version": "1.0", "updateComponents": {
        "surfaceId": "s",
        "components": [{"id": "root", "component": "Text", "text": text}],
    }})
}

// Covers: a surface is drawn once, under the latest call that showed it,
// and not at all once deleted; a call's repeated updates apply once.
// Owner: pure model
#[test]
fn surface_is_drawn_under_the_latest_call_that_showed_it() {
    let mut store = SurfaceStore::default();
    let create = json!({"version": "1.0", "createSurface": {
        "surfaceId": "s",
        "catalogId": rho_a2ui::Catalog::basic().id(),
    }});
    let delete = json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}});
    let steps = [
        ("first", vec![create, text("one")], true, Some("first")),
        ("first", vec![text("repeat")], false, Some("first")),
        ("second", vec![text("two")], true, Some("second")),
        ("third", vec![delete], true, None),
    ];
    for (id, messages, applies, drawn_under) in steps {
        assert_eq!(store.apply(&call(id), "s", &messages), applies, "{id}");
        assert_eq!(
            store.drawn_under("s").map(ToolCallId::as_str),
            drawn_under,
            "{id}"
        );
    }
}

// Covers: a pending answer belongs to a named section through replay;
// a changed template list cannot transfer that state to a new occupant.
// Owner: surface store reconciliation, independent of keyboard navigation.
#[test]
fn pending_answers_belong_to_named_sections_not_row_positions() {
    use super::tree::{Button, Control};
    use rho_a2ui::{Catalog, Express};

    let mut store = SurfaceStore::default();
    let notation =
        Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
    let create = notation.compile(r#"$/items = [{pr: "A", choices: ["hold"]}]
$/pr = "B"
root = Column([named, List(_template($/items, row))])
named = Collapsible("Approve?", Text("Ready"), actions=[Button(Text("Yes"), action=Event("approve", {pr: $/pr}))])
row = List(_template($choices, option))
option = Collapsible("Run?", Text("Ready"), actions=[Button(Text("Go"), action=Event("go"))])"#, "s").unwrap();
    store.apply(&call("start"), "s", &create);
    for pair in store.tree("s").unwrap().focusables.as_chunks::<2>().0 {
        let group = pair[0].target.clone();
        store.open_section("s", &group, true);
        store.answered("s", group, pair[1].target.clone());
    }
    let shift = notation
        .compile(r#"$/items = [{pr: "C", choices: ["hold"]}]"#, "s")
        .unwrap();
    store.apply(&call("replace"), "s", &shift);
    store.begin_replay();
    store.apply(&call("start"), "s", &create);
    store.apply(&call("replace"), "s", &shift);
    store.finish_replay();
    let stops = store.tree("s").unwrap().focusables;
    assert_eq!(stops[0].control, Control::Collapsible { open: true });
    assert_eq!(stops[1].control, Control::Button(Button::Sent));
    assert_eq!(stops[2].control, Control::Collapsible { open: false });
    assert!(matches!(
        stops[3].control,
        Control::Button(Button::Ready { .. })
    ));
    let row = &stops[2].target;
    store.open_section("s", row, true);
    store.answered("s", row.clone(), stops[3].target.clone());
    store.write(
        "s",
        &Pointer::parse("/items").unwrap(),
        json!([{"pr": "D", "choices":["hold"]}]),
    );
    assert_eq!(&store.tree("s").unwrap().focusables, &stops);
    let changed = notation.compile(r#"$/pr = "D""#, "s").unwrap();
    store.apply(&call("change"), "s", &changed);
    assert!(matches!(
        store.tree("s").unwrap().focusables[1].control,
        Control::Button(Button::Ready { .. })
    ));
}
