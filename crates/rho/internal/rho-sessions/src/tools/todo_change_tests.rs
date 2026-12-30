use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

// Covers: a call changes the items it names and no others, or nothing at all
// with an error that names what was asked and the items it could be.
// Owner: todo item changes
#[test]
fn a_change_applies_to_the_items_it_names_or_not_at_all() {
    let list: TodoList = serde_json::from_value(json!({"todos": [
        {"content": "read the code", "status": "completed"},
        {"content": "write", "status": "in_progress"},
        {"content": "write tests\nfor each case", "status": "pending"},
    ]}))
    .unwrap();
    let empty = TodoList::default();
    let update = |item: &str, status: &str| json!({"item": item, "status": status});
    let todo = |content: &str, status: &str| json!({"content": content, "status": status});
    let changed = |todos: serde_json::Value, lines: &[&str]| {
        Ok(Changed {
            list: serde_json::from_value(json!({ "todos": todos })).unwrap(),
            lines: lines.iter().map(|line| (*line).to_owned()).collect(),
        })
    };
    let tests = "write tests\nfor each case";
    let long = "x".repeat(61);
    let cases = [
        (
            "two updates, one by a beginning and one by a whole text others begin with",
            &list,
            json!({"update": [update("write", "completed"), update("write te", "in_progress")]}),
            changed(
                json!([
                    todo("read the code", "completed"),
                    todo("write", "completed"),
                    todo(tests, "in_progress")
                ]),
                &["completed: write", "in_progress: write tests…"],
            ),
        ),
        (
            "remove and add",
            &list,
            json!({"update": [update("read", "removed")], "add": [todo(&long, "pending")]}),
            changed(
                json!([
                    todo("write", "in_progress"),
                    todo(tests, "pending"),
                    todo(&long, "pending")
                ]),
                &["removed: read the code", &format!("pending: {}…", &long[1..])],
            ),
        ),
        (
            "add to an empty list, with the unused fields given empty",
            &empty,
            json!({"todos": null, "update": [], "add": [todo("start", "in_progress")]}),
            changed(json!([todo("start", "in_progress")]), &["in_progress: start"]),
        ),
        (
            "several items begin so",
            &list,
            json!({"update": [update("read", "removed"), update("wri", "completed")]}),
            Err("2 todo items begin with \"wri\". Name one by more of its text, or replace the list with todos:\n- in_progress: \"write\"\n- pending: \"write tests\\nfor each case\"".to_owned()),
        ),
        (
            "unknown item",
            &list,
            json!({"update": [update("ship", "completed")]}),
            Err("no todo item begins with \"ship\". The items are:\n- completed: \"read the code\"\n- in_progress: \"write\"\n- pending: \"write tests\\nfor each case\"".to_owned()),
        ),
        (
            "update of an empty list",
            &empty,
            json!({"update": [update("ship", "completed")]}),
            Err("no todo item begins with \"ship\": the list is empty".to_owned()),
        ),
        (
            "one item twice",
            &list,
            json!({"update": [update("read", "pending"), update("read the", "removed")]}),
            Err("update names \"read the code\" twice".to_owned()),
        ),
        (
            "blank item",
            &list,
            json!({"update": [update(" ", "removed")]}),
            Err("update item must not be empty".to_owned()),
        ),
        (
            "blank new item, numbered as in the call",
            &list,
            json!({"add": [todo("more", "pending"), todo(" ", "pending")]}),
            Err("todo item 2 content must not be empty".to_owned()),
        ),
        (
            "over the limit",
            &list,
            json!({"add": vec![todo("more", "pending"); 48]}),
            Err("todo list has 51 items, limit 50".to_owned()),
        ),
        (
            "a whole list and changes",
            &empty,
            json!({"todos": [], "add": [todo("start", "pending")]}),
            Err("todos replaces the whole list, so it can't go with update or add; nothing was changed".to_owned()),
        ),
    ];
    for (name, list, arguments, expected) in cases {
        let actual = TodoChange::parse(arguments).and_then(|change| match change {
            TodoChange::Items { update, add } => change_items(list, &update, &add),
            TodoChange::Replace(list) => panic!("{name}: replaces the list with {list:?}"),
        });
        assert_eq!(actual, expected, "{name}");
    }
}
