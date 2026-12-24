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

// Covers: an unrelated update, list shift or same-session reset must not
// free an answer before the turn returns to rest.
// Owner: surface store reconciliation, independent of keyboard navigation.
#[test]
fn a_pending_answer_follows_its_section_until_the_section_changes() {
    use super::tree::{Button, Control};
    use rho_a2ui::{Catalog, Express};

    let mut store = SurfaceStore::default();
    let notation =
        Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
    let create = notation
        .compile(
            r#"$/items = [{pr: "A"}, {pr: "B"}]
root = List(_template($/items, item))
item = Collapsible($pr, Text("Ready"), actions=[answer])
answer = Button(Text("Merge"), action=Event("merge", {pr: $pr}))"#,
            "s",
        )
        .unwrap();
    store.apply(&call("start"), "s", &create);
    let mut stops = store.tree("s").unwrap().focusables;
    let answer = stops.pop().unwrap().target;
    let group = stops.pop().unwrap().target;
    store.open_section("s", &group, true);
    store.answered("s", group, answer);
    let check = |store: &SurfaceStore, sent: bool| {
        let tree = store.tree("s").unwrap();
        assert_eq!(
            tree.focusables[0].control,
            Control::Collapsible { open: true }
        );
        assert_eq!(
            matches!(tree.focusables[1].control, Control::Button(Button::Sent)),
            sent
        );
    };
    let shift = notation
        .compile(r#"$/items = [{pr: "B", extra: 1}]"#, "s")
        .unwrap();
    store.apply(&call("shift"), "s", &shift);
    check(&store, /*sent*/ true);
    store.begin_replay();
    store.apply(&call("start"), "s", &create);
    store.apply(&call("shift"), "s", &shift);
    store.finish_replay();
    check(&store, /*sent*/ true);
    let changed = notation
        .compile(r#"$/items = [{pr: "B", extra: 2}]"#, "s")
        .unwrap();
    store.apply(&call("extra"), "s", &changed);
    check(&store, /*sent*/ true);
    let body = notation
        .compile(r#"item_content = Text("Needs review")"#, "s")
        .unwrap();
    store.apply(&call("details"), "s", &body);
    check(&store, /*sent*/ false);
}
