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

// Covers: a field the user has not been in must not open with an error: not
// a new one in a template row, one that came back, or one a replay emptied.
// Owner: surface store reconciliation, independent of keyboard navigation.
#[test]
fn touched_fields_are_forgotten_with_what_they_belonged_to() {
    use super::tree::Node;
    use rho_a2ui::{Catalog, Express};

    let notation =
        Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
    let messages = |code: &str| notation.compile(code, "s").unwrap();
    let update = |code: &str| messages(&format!("surface(\"s\", update=true)\n{code}"));
    let start = messages(
        r#"$/people = [{name: ""}]
root = Column([more, title, List(_template($/people, person))])
more = Collapsible("More", Text("Details"))
title = TextField("Title", $/title)
person = TextField("Name", $name)"#,
    );
    // Whether the title and the person's name count as touched.
    let touched = |store: &SurfaceStore| {
        let mut found = Vec::new();
        let mut pending = vec![store.tree("s").unwrap().root];
        while let Some(node) = pending.pop() {
            match node {
                Node::Column { children, .. } => pending.extend(children.into_iter().rev()),
                Node::Field { label, touched, .. } => found.push((label, touched)),
                _ => {}
            }
        }
        found
    };
    let expect = |title, name| vec![("Title".to_owned(), title), ("Name".to_owned(), name)];
    let visited = || {
        let mut store = SurfaceStore::default();
        store.apply(&call("start"), "s", &start);
        for index in 1..=2 {
            let stop = store.stop("s", index).unwrap();
            store.touch("s", stop);
        }
        assert_eq!(touched(&store), expect(/*title*/ true, /*name*/ true));
        store
    };

    let mut other_row = visited();
    let list = r#"$/people = [{name: "", id: "bob"}]"#;
    other_row.apply(&call("next"), "s", &update(list));
    assert_eq!(
        touched(&other_row),
        expect(/*title*/ true, /*name*/ false),
        "another row"
    );

    let mut came_back = visited();
    let without = "root = Column([more, List(_template($/people, person))])";
    let with = "root = Column([more, title, List(_template($/people, person))])";
    came_back.apply(&call("gone"), "s", &update(without));
    came_back.apply(&call("back"), "s", &update(with));
    assert_eq!(
        touched(&came_back),
        expect(/*title*/ false, /*name*/ true),
        "gone and back"
    );

    let mut replayed = visited();
    replayed.begin_replay();
    replayed.apply(&call("start"), "s", &start);
    replayed.finish_replay();
    assert_eq!(
        touched(&replayed),
        expect(/*title*/ false, /*name*/ false),
        "replayed"
    );
}

// Covers: Send must lock the choices its event brought and no other, or a
// second answer goes out unseen or an open question can't be answered; the
// lock must end with the item it belongs to.
// Owner: surface store reconciliation, independent of keyboard navigation.
#[test]
fn a_sent_choice_is_locked_until_its_item_changes() {
    use super::tree::{Button, Control};
    use rho_a2ui::{Catalog, Express};

    let notation =
        Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
    let create = notation
        .compile(
            r#"$/a = {q1: ["file"], q10: ["yes"], t1: true}
root = Column([q1, q2, q10, t1, one, all])
q1 = Collapsible("Token store?", TextField("Why", $/a/why), actions=[q1_pick], open=true)
q1_pick = ChoicePicker(options=[{label: "File", value: "file"}], value=$/a/q1, displayStyle="chips")
q2 = Collapsible("Arm build?", Text("Body"), actions=[q2_pick])
q2_pick = ChoicePicker(options=[{label: "Yes", value: "yes"}], value=$/a/q2, displayStyle="chips")
q10 = Collapsible("Changelog?", Text("Body"), actions=[q10_pick])
q10_pick = ChoicePicker(options=[{label: "Yes", value: "yes"}], value=$/a/q10, displayStyle="chips")
t1 = Collapsible("Renew the key", Text("Body"), actions=[CheckBox("Done", $/a/t1)])
one = Button(Text("One"), action=Event("answers", {a: $/a/q1}))
all = Button(Text("All"), action=Event("answers", {a: $/a}))"#,
            "s",
        )
        .unwrap();
    let locked = |store: &SurfaceStore| {
        let stops = store.tree("s").unwrap().focusables;
        let locked = stops.into_iter().filter(|stop| stop.locked);
        let paths = locked.map(|stop| match stop.control {
            Control::Choice { binding, .. } | Control::CheckBox { binding } => binding.to_string(),
            other => panic!("{other:?} is locked"),
        });
        paths.collect::<Vec<_>>()
    };
    let sent = |button: usize| {
        let mut store = SurfaceStore::default();
        store.apply(&call("start"), "s", &create);
        let why = Pointer::parse("/a/why").unwrap();
        store.write("s", &why, json!("no vault"));
        let mut buttons = store.tree("s").unwrap().focusables;
        buttons.retain(|stop| matches!(stop.control, Control::Button(_)));
        let Control::Button(Button::Ready { action, .. }) = &buttons[button].control else {
            panic!("the button is not ready");
        };
        store.lock_carried("s", &buttons[button].target.scope, action);
        store
    };
    assert_eq!(locked(&sent(0)), ["/a/q1"], "one path");

    let mut store = sent(1);
    assert_eq!(
        locked(&store),
        ["/a/q1", "/a/q10", "/a/t1"],
        "the whole map"
    );
    let handled = notation
        .compile("surface(\"s\", update=true)\n$/a/q1 = null", "s")
        .unwrap();
    store.apply(&call("handled"), "s", &handled);
    assert_eq!(locked(&store), ["/a/q10", "/a/t1"], "one item handled");
}

// Covers: paging back must not undo an update or revive a deleted surface.
// Owner: transcript surface replay.
#[test]
fn history_pages_keep_the_last_distinct_surface_call() {
    use crate::tui::{daemon_events::DaemonView, tests::test_app};
    let create = json!({"version": "1.0", "createSurface": {
        "surfaceId": "s", "catalogId": rho_a2ui::Catalog::basic().id(),
    }});
    let delete = json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}});
    let page = |id, messages| DaemonView::Surface {
        call: call(id),
        surface: "s".into(),
        messages,
        replayed: true,
    };
    for (tail, expected) in [
        (vec![create.clone(), text("latest")], Some("tail")),
        (vec![delete], None),
        (vec![], Some("edit")),
    ] {
        let mut app = test_app();
        if !tail.is_empty() {
            app.show_surface(call("tail"), "s".into(), &tail, /*replayed*/ true);
        }
        app.prepend_page(
            vec![
                page("create", vec![create.clone(), text("old")]),
                page("edit", vec![text("edited")]),
            ],
            /*more*/ false,
        );
        assert_eq!(
            app.surfaces.store.drawn_under("s").map(ToolCallId::as_str),
            expected
        );
    }
}
