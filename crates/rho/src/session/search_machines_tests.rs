use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::*;

const BUDGET: usize = rho_tools::DEFAULT_MAX_OUTPUT_BYTES;

fn search(arguments: Value) -> Request {
    let mut request = json!({"action": "search", "query": "needle", "scope": "all"});
    let fields = request.as_object_mut().unwrap();
    fields.extend(arguments.as_object().unwrap().clone());
    serde_json::from_value(request).unwrap()
}

/// What `machine` answers: its first `sent` of `total` sessions, `0`, `1`…
fn answer(machine: Option<&str>, sent: usize, total: usize) -> Answer {
    let sessions: Vec<Value> = (0..sent)
        .map(|place| {
            json!({
                "session": place.to_string(), "id": place.to_string(), "workspace": "/w",
                "matching_messages": 1, "excerpts": [], "omitted_matches": 0,
            })
        })
        .collect();
    let result = json!({
        "index": search_index::Refresh::default(),
        "total_sessions": total, "sessions": sessions,
    });
    Answer::read(machine.map(str::to_owned), result).unwrap()
}

fn page(request: &Request, answers: Vec<Answer>, gaps: Gaps) -> Value {
    serde_json::from_str(&merge(request, answers, gaps, BUDGET).unwrap()).unwrap()
}

fn handles(page: &Value) -> Vec<&str> {
    let sessions = page["sessions"].as_array().unwrap();
    let handles = sessions.iter().map(|group| group["session"].as_str());
    handles.map(Option::unwrap).collect()
}

// Covers: pages over several machines that repeat or drop a session, put one
// machine's hits before the others' best, or go on past a hit a machine
// didn't send; and a page, the next or an empty one too, that doesn't name
// the machine it lacks. Owner: the merge of a search over machines.
#[test]
fn pages_take_each_machines_own_order_in_turn() {
    let gaps = || Gaps {
        not_searched: vec!["mac is off".into()],
        ..Gaps::default()
    };
    let answers = || {
        vec![
            answer(None, /*sent*/ 1, /*total*/ 1),
            answer(Some("b"), /*sent*/ 3, /*total*/ 3),
            answer(Some("c"), /*sent*/ 2, /*total*/ 2),
        ]
    };
    let mut walked = Vec::new();
    let mut offset = json!(0);
    while !offset.is_null() {
        let request = search(json!({"limit": 2, "offset": offset}));
        let page = page(&request, answers(), gaps());
        assert_eq!(page["total_sessions"], 6);
        assert_eq!(page["not_searched"], json!(["mac is off"]));
        walked.push(handles(&page).join(" "));
        offset = page["next_offset"].clone();
    }
    assert_eq!(walked, ["0 b:0", "c:0 b:1", "c:1 b:2"]);

    let nothing = page(
        &search(json!({})),
        vec![answer(None, /*sent*/ 0, /*total*/ 0)],
        gaps(),
    );
    assert_eq!(nothing["not_searched"], json!(["mac is off"]));

    // `b` has 3 and could send only 1.
    let cut = || {
        vec![
            answer(None, /*sent*/ 3, /*total*/ 3),
            answer(Some("b"), /*sent*/ 1, /*total*/ 3),
        ]
    };
    let short = page(&search(json!({})), cut(), Gaps::default());
    assert_eq!(handles(&short), ["0", "b:0", "1"]);
    assert_eq!(short["next_offset"], 3);
    let past = merge(
        &search(json!({"offset": 3})),
        cut(),
        Gaps::default(),
        BUDGET,
    );
    assert!(past.is_err(), "{past:?}");
}

// Covers: a session other than the bot's private chat gets other machines'
// hits it didn't ask for, a channel's above all; the chat doesn't, or asks
// them for its own conversation. Owner: which machines a search covers.
#[test]
fn only_the_bots_chat_covers_every_machine_unasked() {
    let home = tempfile::TempDir::new().unwrap();
    let root = home.path().join("sessions");
    let chat = home.path().join(rho_bot::paths::BOT);
    let covered = |cwd: &Path, asked: Value| search(asked).machines(&root, cwd);
    for (cwd, expected) in [
        (chat.clone(), Machines::Every),
        (chat.join("100"), Machines::Here),
        (home.path().join("project"), Machines::Here),
    ] {
        std::fs::create_dir_all(&cwd).unwrap();
        for scope in ["repo", "all"] {
            assert_eq!(covered(&cwd, json!({"scope": scope})), expected);
        }
        let own = covered(&cwd, json!({"scope": "current"}));
        assert_eq!(own, Machines::Here);
        let named = covered(&cwd, json!({"machine": "mac"}));
        assert_eq!(named, Machines::Named("mac".into()));
    }
}
