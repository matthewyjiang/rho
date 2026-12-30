use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::*;

fn mr(user_notes_count: u32) -> MergeRequest {
    serde_json::from_value(json!({
        "title":"Fix", "web_url":"https://gitlab.com/a/b/-/merge_requests/1",
        "state":"opened", "draft":false, "sha":"head",
        "created_at":"2026-12-01T00:00:00Z", "updated_at":"2026-12-02T00:00:00Z",
        "author":{"username":"a"}, "source_branch":"fix", "target_branch":"main",
        "user_notes_count":user_notes_count
    }))
    .unwrap()
}

fn note(id: u64) -> Value {
    json!({"id":id, "author":{"username":"a"}, "body":"Comment",
        "created_at":"2026-12-01T00:00:00Z", "system":false})
}

fn ids(posts: &[Post]) -> Vec<&str> {
    posts.iter().map(|post| post.id.as_str()).collect()
}

// Covers: replies on an old diff must stay with their root and count exactly once for watches.
// Owner: GitLab discussion mapping.
#[test]
fn separates_line_replies_from_interleaved_general_comments() {
    let mut root = note(1);
    root["position"] = json!({"old_path":"before", "new_path":"after", "old_line":7,
        "new_line":null, "head_sha":"previous", "position_type":"text"});
    root["resolved"] = json!(true);
    let mut reply = note(6);
    reply["resolved"] = json!(false);
    let mut system = note(3);
    system["system"] = json!(true);
    let mut resolved = note(7);
    resolved["position"] =
        json!({"new_path":"after", "old_line":9, "new_line":10, "head_sha":"head"});
    resolved["resolved"] = json!(true);
    let mut internal = note(4);
    internal["internal"] = json!(true);
    let rows = serde_json::from_value(json!([
        {"id":"diff", "notes":[root, reply]},
        {"id":"general", "notes":[note(2), note(5)]},
        {"id":"event", "notes":[system]},
        {"id":"single", "individual_note":true, "notes":[internal]},
        {"id":"fixed", "notes":[resolved]}
    ]))
    .unwrap();
    let result = collect(rows, &mr(6)).unwrap();
    assert_eq!(ids(&result.posts), ["2", "4", "5"]);
    let restricted: Vec<bool> = result.posts.iter().map(|post| post.restricted).collect();
    assert_eq!(restricted, [false, true, false]);
    assert_eq!((result.older_posts, result.older_threads), (0, 0));
    let [old, new] = result.threads.as_slice() else {
        panic!("expected two threads")
    };
    assert_eq!(ids(&old.comments), ["1", "6"]);
    assert_eq!(
        old.comments[1].url,
        "https://gitlab.com/a/b/-/merge_requests/1#note_6"
    );
    assert_eq!(
        (
            old.id.as_str(),
            old.path.as_str(),
            old.line,
            old.side,
            old.state
        ),
        (
            "diff",
            "before",
            Some(7),
            Some(ThreadSide::Old),
            ThreadState::Outdated
        )
    );
    assert_eq!(
        (new.path.as_str(), new.line, new.side, new.state),
        (
            "after",
            Some(10),
            Some(ThreadSide::New),
            ThreadState::Resolved
        )
    );
}

#[test]
fn missing_or_repeated_notes_cannot_establish_a_watch_baseline() {
    let row = json!({"id":"one", "notes":[note(1)]});
    for rows in [json!([row]), json!([row, row])] {
        let rows = serde_json::from_value(rows).unwrap();
        assert!(matches!(collect(rows, &mr(2)), Err(ReadError::Failed(_))));
    }
}
