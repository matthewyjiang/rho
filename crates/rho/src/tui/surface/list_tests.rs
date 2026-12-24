use pretty_assertions::assert_eq;
use rho_a2ui::{Catalog, Express};
use rho_sdk::ToolCallId;
use serde_json::{json, Value};

use super::*;
use crate::tui::surface::{
    store::SurfaceStore,
    tree::{Control, Reach, Target},
};

const ITEMS: &str = r#"$/items = []
root = Items($/items, "title", state="state", ask="ask", details=details, answer=Event("answer"), agent="session", open=Event("open"), search=["title"], sort=[{label: "Title", path: "title"}])
details = Collapsible($title, Text("more"), actions=[Button(Text("Retry"), action=Event("retry", {id: $id}))])"#;

struct Shown {
    store: SurfaceStore,
    calls: usize,
}

impl Shown {
    fn new(layout: &str, items: Value) -> Self {
        let notation =
            Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
        let mut shown = Self {
            store: SurfaceStore::default(),
            calls: 0,
        };
        shown.apply(&notation.compile(layout, "s").unwrap());
        shown.data(items);
        shown.hold(true);
        shown
    }

    fn apply(&mut self, messages: &[Value]) {
        self.calls += 1;
        let call = ToolCallId::from_string(format!("call{}", self.calls)).unwrap();
        assert!(self.store.apply(&call, "s", messages));
        self.store.settle();
    }

    fn data(&mut self, items: Value) {
        self.apply(&[json!({"version": "1.0", "updateDataModel": {
            "surfaceId": "s", "path": "/items", "value": items,
        }})]);
    }

    fn hold(&mut self, held: bool) {
        let root = root();
        self.store.hold(held.then_some(("s", &root)));
    }

    fn list(&mut self) -> &mut List {
        self.store.list_mut("s", &root()).unwrap()
    }

    fn press(&mut self, keys: &str) -> Outcome {
        let mut outcome = Outcome::Done;
        for key in keys.split(' ') {
            let key = KeyEvent::new(key_code(key), KeyModifiers::NONE);
            outcome = self.list().press(key).unwrap();
        }
        self.store.settle();
        outcome
    }

    /// The rows, the cursor's with `>`.
    fn rows(&mut self) -> String {
        let view = self.list().view().clone();
        let row = |(at, row): (usize, &ListRow)| {
            let name = match row {
                ListRow::Heading { name, .. } => format!("[{name}]"),
                ListRow::Item { row, .. } => row.id.clone(),
                ListRow::Asks { folded } => format!("+{folded}"),
            };
            format!("{}{name}", if view.cursor == Some(at) { ">" } else { "" })
        };
        let rows = view.rows.iter().enumerate().map(row);
        rows.collect::<Vec<_>>().join(" ")
    }

    fn controls(&self) -> Vec<(Control, Reach)> {
        let tree = self.store.tree("s").unwrap();
        let controls = tree.focusables.into_iter();
        controls
            .map(|focusable| (focusable.control, focusable.reach))
            .collect()
    }
}

fn key_code(key: &str) -> KeyCode {
    match key {
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "tab" => KeyCode::Tab,
        "enter" => KeyCode::Enter,
        "end" => KeyCode::End,
        letter => KeyCode::Char(letter.chars().next().unwrap()),
    }
}

fn root() -> Target {
    Target {
        component: "root".to_owned(),
        scope: Scope::root(),
    }
}

fn item(id: &str, state: &str) -> Value {
    json!({ "id": id, "title": format!("item {id}"), "state": state })
}

// Covers: while the keyboard is in a list, new data must neither move the
// cursor to another item nor any row, or Enter would act on the wrong one;
// once it leaves, the list is in order again.
// Owner: pure model
#[test]
fn new_data_moves_no_row_while_the_keyboard_is_in_the_list() {
    let running =
        |ids: &[&str]| -> Vec<Value> { ids.iter().map(|id| item(id, "running")).collect() };
    let mut shown = Shown::new(ITEMS, json!(running(&["a", "b", "c"])));
    shown.press("down");
    assert_eq!(shown.rows(), "[Moving] a >b c");
    let mut data = running(&["new", "c", "b", "a"]);
    data[1]["state"] = json!("failed");
    shown.data(json!(data));
    assert_eq!(shown.rows(), "[Moving] a >b c");
    let head = shown.list().view().head.clone();
    assert_eq!((head.unseen.new, head.unseen.moved), (1, 1));
    // The item it is on stays, though the data dropped it.
    shown.data(json!([data[1].clone(), data[3].clone()]));
    assert_eq!(shown.rows(), "[Moving] a >b c");
    shown.press("n");
    assert_eq!(shown.rows().replace('>', ""), "[Needs you] c [Moving] a");
    shown.hold(false);
    assert_eq!(shown.rows().replace('>', ""), "[Needs you] c [Moving] a");
}

// Covers: keys must open and close what the cursor is on, lead out at both
// ends, and send the event that opens an agent only from an item that has
// one, in that item's scope.
// Owner: pure model
#[test]
fn keys_walk_the_rows_and_open_what_they_are_on() {
    let mut with_agent = item("f", "failed");
    with_agent["session"] = json!({ "id": "a1", "state": "ended" });
    let mut shown = Shown::new(ITEMS, json!([with_agent, item("g", "passed")]));
    let out = |forward| Outcome::Out { forward };
    let cases = [
        ("right", Outcome::Done, "[Needs you] >f [Done] g", true),
        ("tab", Outcome::Inside, "[Needs you] >f [Done] g", true),
        ("left", Outcome::Done, "[Needs you] >f [Done] g", false),
        ("left", Outcome::Done, ">[Needs you] f [Done] g", false),
        ("left", Outcome::Done, ">[Needs you] [Done] g", false),
        ("up", out(false), ">[Needs you] [Done] g", false),
        ("end", Outcome::Done, "[Needs you] [Done] >g", false),
        ("down", out(true), "[Needs you] [Done] >g", false),
        ("enter", Outcome::Done, "[Needs you] [Done] >g", true),
    ];
    for (at, (key, outcome, rows, open)) in cases.into_iter().enumerate() {
        assert_eq!(shown.press(key), outcome, "{at}: {key}");
        assert_eq!(shown.rows(), rows, "{at}: {key}");
        let view = shown.list().view();
        let opened = |row: &ListRow| matches!(row, ListRow::Item { open: true, .. });
        assert_eq!(view.rows.iter().any(opened), open, "{at}: {key}");
    }
    shown.press("up up right down");
    let Outcome::Send { scope, action } = shown.press("enter") else {
        panic!("Enter opens the agent");
    };
    let Action::Event(event) = *action else {
        panic!("an event opens the agent");
    };
    assert_eq!((scope.path(), event.name.as_str()), ("/items/0", "open"));
}

// Covers: only the controls of the cursor's row are reached from the list.
// A section opened in one item, and an answer sent there, must follow the
// item to its new place and never show on the one that took its old place.
// Owner: surface store reconciliation
#[test]
fn what_was_chosen_in_an_item_follows_the_item() {
    let ask = |id: &str| {
        let mut item = item(id, "failed");
        item["ask"] = json!({ "text": format!("{id}?"), "options": ["yes"] });
        item
    };
    let mut shown = Shown::new(ITEMS, json!([ask("a"), ask("b")]));
    shown.press("right");
    let place = |shown: &Shown| {
        let tree = shown.store.tree("s").unwrap();
        let opened = tree
            .focusables
            .into_iter()
            .find(|focusable| matches!(focusable.control, Control::Collapsible { open: true }));
        opened.map(|focusable| focusable.target.scope.path().to_owned())
    };
    let section = shown.store.tree("s").unwrap().focusables.into_iter();
    let section = section
        .map(|focusable| (focusable.target, focusable.control))
        .find(|(_, control)| matches!(control, Control::Collapsible { .. }))
        .unwrap();
    shown.store.open_section("s", &section.0, true);
    shown.list().answer("a", "yes".to_owned(), "a?".to_owned());
    assert_eq!(place(&shown).as_deref(), Some("/items/0"));
    let reach = |shown: &Shown, item: &str| {
        let of =
            |control: &Control| matches!(control, Control::Answer { item: own, .. } if own == item);
        shown
            .controls()
            .into_iter()
            .find(|(control, _)| of(control))
            .unwrap()
    };
    assert_eq!(reach(&shown, "a").1, Reach::Inside(root()));
    assert_eq!(reach(&shown, "b").1, Reach::Never);

    shown.data(json!([ask("new"), ask("b"), ask("a")]));
    assert_eq!(place(&shown).as_deref(), Some("/items/2"));
    let sent = |shown: &Shown, item: &str| matches!(reach(shown, item).0, Control::Answer { sent, .. } if sent);
    assert!(sent(&shown, "a") && !sent(&shown, "b"));

    // Another question is not answered yet.
    let mut again = ask("a");
    again["ask"]["text"] = json!("sure?");
    shown.data(json!([again]));
    assert!(!sent(&shown, "a"));
}

// Covers: a same-session replay builds every surface again, and must leave
// the reader where they were in a list.
// Owner: surface store replay
#[test]
fn a_replay_keeps_the_place_and_the_search() {
    let mut shown = Shown::new(ITEMS, json!([item("a", "running"), item("b", "running")]));
    shown.press("/ b enter right");
    assert_eq!(shown.rows(), "[Moving] >b");
    let notation =
        Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
    let create = notation.compile(ITEMS, "s").unwrap();
    shown.store.begin_replay();
    shown.apply(&create);
    shown.data(json!([
        item("a", "running"),
        item("b", "running"),
        item("c", "running")
    ]));
    assert!(shown.store.finish_replay());
    shown.store.settle();
    assert_eq!(shown.rows(), "[Moving] >b");
    assert!(shown.controls().len() > 1, "its details stay open");
}

// Covers: a list without a row, for want of data or of a match, must take
// every key.
// Owner: pure model
#[test]
fn an_empty_list_takes_every_key() {
    for items in [json!([]), json!([item("a", "running")])] {
        let mut shown = Shown::new(ITEMS, items);
        shown.press("/ z enter");
        for key in [
            "tab", "right", "left", "enter", "up", "down", "end", " ", "n", "g", "s",
        ] {
            let key = KeyEvent::new(key_code(key), KeyModifiers::NONE);
            let _ = shown.list().press(key);
        }
        shown.press("f down enter x f");
    }
}
