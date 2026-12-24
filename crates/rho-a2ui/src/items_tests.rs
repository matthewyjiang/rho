use serde_json::{json, Value};

use super::*;
use crate::{
    Action, Catalog, Express, Functions, MessageProcessor, Resolved, State, Validation,
    ValidationConfig,
};

const LAYOUT: &str = r#"$/items = []
root = Items($/items, "title", state="state", level="level", age="age", ask="ask",
  line=[{path: "fields/site"}, {path: "fields/hours", label: "Backup", unit: " h"}], details=details,
  group=[{label: "Site", path: "fields/site", empty: "No site yet"}, {label: "Open", path: "fields/open"}],
  filter=[{label: "Site", path: "fields/site"}, {label: "Severity", path: "level"}],
  sort=[{label: "Least backup", path: "fields/hours"}, {label: "Most backup", path: "fields/hours", descending: true}],
  search=["title", "fields/site"], agent="session")
details = Column([Text(formatString("${@index()}: ${title}")), facts])
facts = Facts([{label: "Site", path: "fields/site"}, {label: "Open", path: "fields/open"}, {label: "Backup", path: "fields/hours", unit: " h"}])"#;

fn surface(layout: &str) -> MessageProcessor {
    let express =
        Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
    let messages = express.compile(layout, "s").unwrap();
    let mut processor = MessageProcessor::new(Validation::Check(ValidationConfig::STRICT));
    processor
        .add_catalog(Catalog::basic().clone(), Functions::basic())
        .unwrap();
    processor
        .add_catalog(Catalog::rho().clone(), Functions::new())
        .unwrap();
    let processed = processor.process(&Value::Array(messages));
    assert_eq!(processed.outbound, [], "{layout}");
    processor
}

fn items(layout: &str, data: &[Value]) -> Items {
    let processor = surface(layout);
    let surface = processor.surface("s").unwrap();
    let mut items = Items::new(ItemsSpec::read(surface, "root", &Scope::root()).unwrap());
    items.replace(data);
    items
}

fn item(id: &str, state: &str, site: &str) -> Value {
    json!({ "id": id, "title": format!("Item {id}"), "state": state, "fields": { "site": site } })
}

/// The lines as text: a heading in brackets, an item by its id.
fn lines(items: &Items) -> String {
    let lines = items.lines().into_iter().map(|line| match line {
        Line::Heading {
            name,
            count,
            folded,
            ..
        } => format!("[{name} {count}{}]", if folded { " folded" } else { "" }),
        Line::Item { row, at, .. } => {
            format!("{}{}", row.id, if at.is_none() { " gone" } else { "" })
        }
        Line::Asks { folded } => format!("+{folded}"),
    });
    lines.collect::<Vec<_>>().join(" ")
}

#[test]
fn an_item_stands_by_its_state_and_its_agent() {
    let mut items = items(LAYOUT, &[]);
    let cases = [
        ("failed", None, Standing::NeedsYou),
        ("approval", None, Standing::NeedsYou),
        ("failed", Some("running"), Standing::BeingFixed),
        ("failed", Some("needs_you"), Standing::NeedsYou),
        ("disabled", None, Standing::Off),
        ("running", None, Standing::Moving),
        ("waiting", None, Standing::Waiting),
        ("blocked", None, Standing::Waiting),
        ("passed", None, Standing::Done),
        ("skipped", None, Standing::Done),
    ];
    for (state, agent, standing) in cases {
        let agent = agent.map(|state| json!({ "id": "s", "state": state }));
        let thing = json!({ "id": "a", "state": state, "session": agent });
        items.replace(std::slice::from_ref(&thing));
        assert_eq!(items.counts(), [(standing, 1)], "{thing}");
    }
}

#[test]
fn the_most_pressing_group_and_row_come_first_and_what_has_no_value_last() {
    let mut data = vec![
        item("a", "done", "York"),
        item("b", "running", "Oslo"),
        item("c", "failed", "York"),
        item("d", "disabled", "Bern"),
        json!({ "id": "e", "state": "disabled" }),
        item("f", "running", "Bern"),
    ];
    data[1]["level"] = json!("low");
    data.push(item("g", "running", "Oslo"));
    data[6]["level"] = json!("critical");
    let mut items = items(LAYOUT, &data);
    let by_site = "[Needs you 1] c [Bern 2] d f [No site yet 1] e [Oslo 2] g b [York 1] a";
    assert_eq!(lines(&items), by_site);
    items.group_by(Grouping::Standing);
    assert_eq!(
        lines(&items),
        "[Needs you 1] c [Switched off 2] d e [Moving 3] g b f [Done 1] a"
    );
    items.group_by(Grouping::Nothing);
    assert_eq!(lines(&items), "[Needs you 1] c d e g b f a");
}

#[test]
fn an_order_of_the_layout_puts_items_without_the_value_last_either_way() {
    let hours = |id: &str, hours: Value| json!({ "id": id, "state": "running", "fields": { "hours": hours } });
    let data = [
        hours("a", json!(10)),
        hours("b", Value::Null),
        hours("c", json!(9.5)),
    ];
    let mut items = items(LAYOUT, &data);
    items.group_by(Grouping::Nothing);
    for (order, want) in [(None, "a b c"), (Some(0), "c a b"), (Some(1), "a c b")] {
        items.order_by(order);
        assert_eq!(lines(&items), want, "{order:?}");
    }
}

#[test]
fn a_change_reads_only_its_item_and_one_that_goes_moves_the_rest_up() {
    let data = [
        item("a", "done", "York"),
        item("b", "done", "York"),
        item("c", "done", "York"),
    ];
    let mut items = items(LAYOUT, &data);
    let kept = Arc::clone(items.row("c").unwrap());
    assert_eq!(items.change(&item("b", "running", "York")), 1);
    assert_eq!(items.change(&item("d", "running", "York")), 3);
    assert!(Arc::ptr_eq(&kept, items.row("c").unwrap()));
    assert_eq!(items.remove("a"), Some(0));
    assert_eq!(items.remove("a"), None);
    assert!(Arc::ptr_eq(&kept, items.row("c").unwrap()));
    let places: Vec<_> = items
        .lines()
        .into_iter()
        .filter_map(|line| match line {
            Line::Item { row, at, .. } => Some((row.id.clone(), at.unwrap())),
            Line::Heading { .. } | Line::Asks { .. } => None,
        })
        .collect();
    let want = [("b", 0), ("d", 2), ("c", 1)].map(|(id, at)| (id.to_owned(), at));
    assert_eq!(places, want);
    assert_eq!(items.scope(2), Scope::item("/items/2".to_owned(), 2));
}

/// A write below the list reads the items it touches, wherever it lands.
#[test]
fn a_write_to_the_data_model_reaches_the_list() {
    let mut data = DataModel::new(json!({
        "items": [item("a", "done", "York"), item("b", "done", "York")], "other": 1,
    }));
    let mut items = items(LAYOUT, &[]);
    let mut write = |path: &str, value: Value| {
        let path = Pointer::parse(path).unwrap();
        data.set(&path, value).unwrap();
        (items.written(&data, &path), lines(&items))
    };
    let cases = [
        ("/other", json!(2), false, ""),
        (
            "/",
            json!({ "items": [item("a", "done", "York"), item("b", "done", "York")] }),
            true,
            "[York 2] a b",
        ),
        (
            "/items/1/state",
            json!("failed"),
            true,
            "[Needs you 1] b [York 1] a",
        ),
        (
            "/items/2",
            item("c", "running", "York"),
            true,
            "[Needs you 1] b [York 2] c a",
        ),
        // Null takes an item out and leaves the others at their places.
        ("/items/0", Value::Null, true, "[Needs you 1] b [York 1] c"),
        (
            "/items/5",
            item("d", "done", "York"),
            true,
            "[Needs you 1] b [York 2] c d",
        ),
        (
            "/items",
            json!([item("d", "done", "Bern")]),
            true,
            "[Bern 1] d",
        ),
    ];
    for (path, value, touched, want) in cases {
        assert_eq!(write(path, value), (touched, want.to_owned()), "{path}");
    }
}

#[test]
fn nothing_moves_while_the_person_is_in_the_list() {
    let data = [item("a", "running", "York"), item("b", "running", "York")];
    let mut items = items(LAYOUT, &data);
    items.enter(Some("a"));
    items.change(&item("b", "failed", "York"));
    items.change(&item("new", "failed", "York"));
    assert_eq!(lines(&items), "[York 2] a b");
    assert_eq!(items.unseen(), Unseen { new: 1, moved: 1 });
    // What the row says is new, though its place is old.
    assert_eq!(items.row("b").unwrap().state, Some(State::Failed));
    items.arrange();
    assert_eq!(lines(&items), "[Needs you 2] b new [York 1] a");
    assert_eq!(items.unseen(), Unseen::default());
    items.leave();
    items.remove("new");
    assert_eq!(lines(&items), "[Needs you 1] b [York 1] a");
}

/// The focused row stays when a filter or the data drops it, until the
/// person leaves it. So Enter never lands on the row that took its place.
#[test]
fn the_row_the_person_is_on_stays_until_they_leave_it() {
    let data = [item("a", "running", "York"), item("b", "running", "York")];
    for drop in [
        (|items: &mut Items| _ = items.change(&item("a", "done", "York"))) as fn(&mut Items),
        |items| _ = items.remove("a"),
    ] {
        let mut items = items(LAYOUT, &data);
        items.show_only(Some(Standing::Moving));
        items.enter(Some("a"));
        drop(&mut items);
        let shown = lines(&items).replace(" gone", "");
        assert_eq!(shown, "[York 2] a b");
        items.enter(Some("b"));
        assert_eq!(lines(&items), "[York 1] b");
    }
}

#[test]
fn many_questions_fold_but_never_the_one_the_person_is_on() {
    let ask = |id: &str| {
        let mut item = item(id, "needs_you", "York");
        item["ask"] = json!({ "text": "Move them?", "options": ["yes", "no"] });
        item
    };
    let ids = ["a", "b", "c", "d", "e"];
    let mut data: Vec<Value> = ids.iter().map(|id| ask(id)).collect();
    let mut items = items(LAYOUT, &data);
    assert_eq!(lines(&items), "[Needs you 5] a b c +2");
    items.enter(Some("e"));
    assert_eq!(lines(&items), "[Needs you 5] a b c e +1");
    items.leave();
    items.show_all_asks(true);
    assert_eq!(lines(&items), "[Needs you 5] a b c d e +0");
    items.show_all_asks(false);
    data.pop();
    items.replace(&data);
    assert_eq!(lines(&items), "[Needs you 4] a b c d");
}

#[test]
fn search_filters_and_counts_narrow_each_other() {
    let mut data = vec![
        item("a", "running", "York"),
        item("b", "failed", "York"),
        item("c", "running", "Oslo"),
        json!({ "id": "d", "title": "Item d", "state": "running" }),
    ];
    data[0]["level"] = json!("high");
    data[1]["level"] = json!("low");
    data[2]["level"] = json!("critical");
    let mut items = items(LAYOUT, &data);
    let offers = |items: &Items, filter| -> Vec<(String, usize, bool)> {
        let offers = items.offers(filter).into_iter();
        offers
            .map(|offer| (offer.name, offer.count, offer.picked))
            .collect()
    };
    let named = |offers: &[(&str, usize, bool)]| -> Vec<(String, usize, bool)> {
        let offers = offers.iter();
        offers
            .map(|(name, count, picked)| ((*name).to_owned(), *count, *picked))
            .collect()
    };
    // Levels come worst first, other values the most common first.
    assert_eq!(
        offers(&items, 1),
        named(&[
            ("Critical", 1, false),
            ("High", 1, false),
            ("Low", 1, false),
            ("No severity", 1, false)
        ])
    );
    items.pick(0, Some("York"));
    items.pick(0, None);
    assert_eq!(
        items.counts(),
        [(Standing::NeedsYou, 1), (Standing::Moving, 2)]
    );
    // A filter counts what it would add, so its own picks don't narrow it.
    assert_eq!(
        offers(&items, 0),
        named(&[("York", 2, true), ("Oslo", 1, false), ("No site", 1, true)])
    );
    items.show_only(Some(Standing::Moving));
    assert_eq!(lines(&items), "[York 1] a [No site yet 1] d");
    // The group picked doesn't narrow the counts it is picked from.
    assert_eq!(
        items.counts(),
        [(Standing::NeedsYou, 1), (Standing::Moving, 2)]
    );
    items.search("  YORK item ");
    assert_eq!(lines(&items), "[York 1] a");
    items.clear();
    assert_eq!(items.lines().len(), 8);
}

#[test]
fn a_row_leaves_out_what_its_heading_says_and_a_bare_value_gets_its_label() {
    let mut data = item("a", "done", "York");
    data["fields"]["hours"] = json!(4);
    data["fields"]["open"] = json!(true);
    let mut items = items(LAYOUT, &[data]);
    let row = Arc::clone(items.row("a").unwrap());
    let site = Group::Value(Some("York".to_owned()));
    assert_eq!(items.second_line(&row, &site), ["Backup 4 h"]);
    items.group_by(Grouping::By(1));
    assert_eq!(lines(&items), "[Open: Yes 1] a");
    let open = Group::Value(Some("Yes".to_owned()));
    assert_eq!(items.second_line(&row, &open), ["York", "Backup 4 h"]);
}

/// Items without an id, or with one that is taken, are all kept.
#[test]
fn every_item_gets_an_id_of_its_own() {
    let data = [
        json!({ "id": "#1" }),
        json!({}),
        json!({ "id": "x" }),
        json!({ "id": "x" }),
    ];
    let mut items = items(LAYOUT, &data);
    assert_eq!(items.total(), 4);
    assert_eq!(items.lines().len(), 5);
    let ids: std::collections::HashSet<_> =
        (0..4).map(|at| items.at(at).unwrap().id.clone()).collect();
    assert_eq!(ids.len(), 4);
    items.remove("#1");
    items.change(&json!({}));
    assert_eq!(items.lines().len(), 5);
}

/// Text in an item is a stranger's. No control character reaches a client,
/// which may hand it to a terminal.
#[test]
fn control_characters_never_come_through() {
    let title = "red\u{1b}[31m\n\u{7}alert";
    let data = json!({ "id": "a", "title": title, "state": "done", "fields": { "site": title } });
    let items = items(LAYOUT, &[data]);
    let row = items.row("a").unwrap();
    let said = [
        row.title.clone(),
        items.second_line(row, &Group::Rest).concat(),
    ];
    for said in said {
        assert_eq!(said, "red [31m alert");
    }
}

/// `details` resolve in the scope of each item, so a surface is
/// checked as it draws: at the root, `@index` alone would refuse this one.
#[test]
fn details_resolve_in_the_scope_of_each_item() {
    let mut processor = surface(LAYOUT);
    let list = Pointer::parse("/items").unwrap();
    let mut data = item("a", "done", "York");
    data["fields"]["open"] = json!(false);
    let model = processor.surface_mut("s").unwrap();
    model
        .set_data(&list, json!([data, item("b", "done", "Oslo")]))
        .unwrap();
    let root = processor.resolve("s", "root", &Scope::root()).unwrap();
    let Some(Resolved::Children(details)) = root.properties.get("details") else {
        panic!("details isn't a child for each item");
    };
    let scopes: Vec<_> = details.iter().map(|child| child.scope.path()).collect();
    assert_eq!(scopes, ["/items/0", "/items/1"]);
    let surface = processor.surface("s").unwrap();
    let fact = |label: &str, value: &str| Fact {
        label: label.to_owned(),
        value: value.to_owned(),
    };
    // A value that isn't there is left out.
    assert_eq!(
        Fact::read(surface, "facts", &details[0].scope),
        [fact("Site", "York"), fact("Open", "No")]
    );
}

#[test]
fn an_action_carries_which_answer_it_was() {
    let action = |context: Value| {
        Action::from_json(&json!({ "event": { "name": "answer", "context": context } })).unwrap()
    };
    let bound = json!({ "item": { "@path": "id" } });
    let mut want = bound.clone();
    want["answer"] = json!("yes");
    assert_eq!(with_context(&action(bound), "answer", "yes"), action(want));
    assert_eq!(
        with_context(&action(json!({})), "answer", "yes"),
        action(json!({ "answer": "yes" }))
    );
}

/// Of rows that press alike, the one whose agent waits for an answer is first.
#[test]
fn a_row_whose_agent_asks_comes_before_its_equals() {
    let mut asks = item("b", "failed", "York");
    asks["session"] = json!({ "id": "s", "state": "needs_you" });
    let items = items(LAYOUT, &[item("a", "failed", "York"), asks]);
    assert_eq!(lines(&items), "[Needs you 2] b a");
    let agent = items.row("b").and_then(|row| row.agent.as_ref());
    assert_eq!(agent.map(|agent| agent.id.as_str()), Some("s"));
}
