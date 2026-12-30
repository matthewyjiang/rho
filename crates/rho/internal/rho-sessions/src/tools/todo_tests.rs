use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

// Covers: malformed replacement lists must fail instead of showing misleading
// progress; valid lists report all status counts, including an empty reset.
// Owner: todo whole-list replacement.
#[test]
fn todo_lists_validate_and_summarize() {
    let pending = json!({"content": "next step", "status": "pending"});
    let invalid = |message: &str| Err(message.to_owned());
    let cases = [
        (
            json!({"todos": [{"content": "step", "status": "unknown"}]}),
            invalid("invalid todo arguments: unknown variant `unknown`, expected one of `pending`, `in_progress`, `completed`"),
        ),
        (
            json!({"todos": [{"content": "", "status": "pending"}]}),
            invalid("todo item 1 content must not be empty"),
        ),
        (
            json!({"todos": [{"content": " \n\t", "status": "pending"}]}),
            invalid("todo item 1 content must not be empty"),
        ),
        (
            json!({"todos": [
                {"content": "one", "status": "in_progress"},
                {"content": "two", "status": "in_progress"}
            ]}),
            Ok("2 todos: 0 completed, 2 in progress, 0 pending".into()),
        ),
        (
            json!({"todos": vec![pending.clone(); 51]}),
            invalid("todo list has 51 items, limit 50"),
        ),
        (
            json!({"todos": vec![pending; 50]}),
            Ok("50 todos: 0 completed, 0 in progress, 50 pending".into()),
        ),
        (
            json!({"todos": []}),
            Ok("0 todos: 0 completed, 0 in progress, 0 pending".into()),
        ),
        (
            json!({"todos": [
                {"content": "done", "status": "completed"},
                {"content": "working", "status": "in_progress"},
                {"content": "later", "status": "pending"}
            ]}),
            Ok("3 todos: 1 completed, 1 in progress, 1 pending".into()),
        ),
        (
            json!({}),
            invalid("give todos for a whole list, or update or add to change items"),
        ),
    ];
    for (arguments, expected) in cases {
        let actual = TodoChange::parse(arguments.clone())
            .and_then(|change| TodoState::default().apply(change))
            .map(|output| output.content().to_owned());
        assert_eq!(actual, expected, "arguments: {arguments}");
    }
}
