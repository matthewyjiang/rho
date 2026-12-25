use pretty_assertions::assert_eq;

use super::*;

// Covers: an answer's text is its JSON on one line, whatever its strings
// hold, then the told line; a list names a worktree's path only where it is
// not the entry's workspace, and reads back whole; the data is the whole
// result, as the schema scripts read says.
// Owner: the sessions tool's answers, read by models, scripts and cards.
#[test]
fn answers_lose_no_field() {
    let entry = |workspace: &str, worktree: Value| {
        json!({
            "session": "laptop:s-1", "workspace": workspace, "state": "queued",
            "queue": {"budget": "agent_concurrency", "limit": 1, "position": 2},
            "opened_by": "agent", "title": "Fix \"it\"", "updated_at": 1, "error": "boom",
            "parent": "s-0", "worktree": worktree,
        })
    };
    let worktree = json!({"branch": "rho/fix", "path": "/t/fix", "origin": "/src"});
    let pathless = json!({"branch": "rho/fix", "origin": "/src"});
    let unreachable = json!([{"machine": "mini", "error": "no route"}]);
    let whole = json!({
        "sessions": [entry("/t/fix", worktree.clone()), entry("/t/fix/crates", worktree.clone())],
        "more": true, "unreachable": unreachable,
    });
    let shown = json!({
        "sessions": [entry("/t/fix", pathless), entry("/t/fix/crates", worktree.clone())],
        "more": true, "unreachable": unreachable,
    });
    let empty = json!({"sessions": [], "more": false});
    let new = json!({"session": "s-1", "workspace": "/t/fix", "worktree": worktree});
    let read = json!({
        "session": "s-1", "title": "Fix it", "text": "user: \"a\"\n\tb\\",
        "start": 0, "end": 14, "total_chars": 20, "next_start": 14,
    });
    let wait = json!({
        "session": "s-1", "state": "waiting_for_input", "done": true, "turn": "t-1", "cursor": "s:4",
        "inputs": [{"id": 7, "ask": {"kind": "question", "title": "Pick", "questions": [{
            "id": "fix", "prompt": "Which?", "selection": "one", "allow_other": true,
            "required": true, "choices": [{"value": "a", "label": "A"}],
        }]}}],
    });
    let steer = json!({"id": "steer-1", "session": "s-1", "title": "Fix it"});
    let named = json!({"session": "s-1"});
    let validator = jsonschema::validator_for(&schema()).unwrap();

    for (action, result, shown, told) in [
        (Action::List, &whole, &shown, None),
        (Action::List, &empty, &empty, None),
        (Action::New, &new, &new, Some("told")),
        (Action::Read, &read, &read, None),
        (Action::Wait, &wait, &wait, None),
        (Action::Steer, &steer, &steer, None),
        (Action::Prompt, &named, &named, Some("told")),
    ] {
        let answer = output(action, result.clone(), told);
        let (text, line) = match answer.content().split_once('\n') {
            Some((text, line)) => (text, Some(line)),
            None => (answer.content(), None),
        };
        assert_eq!(
            (serde_json::from_str(text).ok().as_ref(), line),
            (Some(shown), told)
        );
        assert_eq!(answer.structured_content(), Some(result));
        assert!(validator.is_valid(result), "{result}");
        if action == Action::List {
            let read_back = listed(answer.content()).map(|list| json!(list));
            assert_eq!(read_back.as_ref(), Some(result));
        }
    }
}
