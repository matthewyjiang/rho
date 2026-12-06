use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, InputRequestId, SessionId};

use super::{Category, Due};

fn session() -> SessionId {
    SessionId::new("sess-1")
}

fn approval(id: u64, command: &str) -> wire::SessionEvent {
    requested(
        id,
        wire::Ask::Approval(wire::ApprovalAsk {
            source: wire::ApprovalSource::Rho,
            operation: wire::Operation::RunProcess {
                program: PathBuf::from("/bin/sh"),
                args: Vec::new(),
                shell_command: Some(command.to_owned()),
                cwd: PathBuf::from("/repo"),
            },
            reason: String::new(),
        }),
        /*held_by*/ None,
    )
}

/// Request `id` asking `ask`, which the session `held_by` holds, or the
/// person when `None`.
fn requested(id: u64, ask: wire::Ask, held_by: Option<&str>) -> wire::SessionEvent {
    let mut request = wire::InputRequest {
        id: InputRequestId(id),
        ask,
        tool_call: None,
        timeout: None,
        asker: wire::InputAsker::Turn,
        subagent: None,
        told_starter: false,
        held_by: None,
    };
    request.set_held_by(held_by.map(SessionId::new));
    wire::SessionEvent::InputRequested {
        request: Box::new(request),
    }
}

fn question(id: u64, held_by: Option<&str>) -> wire::SessionEvent {
    requested(
        id,
        wire::Ask::Question(wire::QuestionAsk {
            title: String::new(),
            reason: None,
            questions: Vec::new(),
        }),
        held_by,
    )
}

/// The push the spell `event`'s request starts is due.
fn due(event: &wire::SessionEvent) -> Due {
    let wire::SessionEvent::InputRequested { request } = event else {
        unreachable!("an opened request")
    };
    super::due_for(&session(), request)
}

// Covers: the push a spell's request makes names it, its kind, a one-line
// question from its first line, the lock-screen choices for its kind, and
// a fingerprint of its ask that differs for another ask.
// Owner: push trigger (pure).
#[test]
fn a_spells_request_becomes_its_push() {
    let first = due(&approval(1, "cargo test\nmore"));
    assert_eq!(
        first,
        Due {
            session: session(),
            request: InputRequestId(1),
            fingerprint: first.fingerprint.clone(),
            category: Category::Approval,
            question: "Run cargo test".to_owned(),
            choices: Some(vec!["Allow once".to_owned(), "Deny".to_owned()]),
        }
    );
    assert!(first.fingerprint.is_some());
    assert_ne!(first.fingerprint, due(&approval(1, "rm -rf /")).fingerprint);
    assert_eq!(
        (
            due(&question(2, None)).category,
            due(&question(2, None)).choices
        ),
        (Category::Question, None)
    );
}

// Covers: an ask's fingerprint is the one `docs/push.md`'s vector names for
// the same ask, differs for another ask, and does not depend on the order
// its JSON's keys come in, which `preserve_order` would keep.
// Owner: push trigger (pure).
#[test]
fn an_asks_fingerprint_is_its_sorted_json_hashed() {
    let wire::SessionEvent::InputRequested { request } = approval(1, "cargo test") else {
        unreachable!("an opened request")
    };
    let of = |ask: &wire::Ask| super::ask_fingerprint(ask).map(|fp| fp.as_str().to_owned());
    assert_eq!(of(&request.ask).as_deref(), Some("EcYTbjOkUQSGXUGCQXDDTg"));
    let wire::SessionEvent::InputRequested { request: other } = approval(1, "rm -rf /") else {
        unreachable!("an opened request")
    };
    assert_ne!(of(&other.ask), of(&request.ask));

    let mut reversed = serde_json::Map::new();
    reversed.insert(
        "b".to_owned(),
        serde_json::json!({"z": 1, "a": [{"y": 2, "x": 3}]}),
    );
    reversed.insert("a".to_owned(), serde_json::json!(0));
    assert_eq!(
        serde_json::to_string(&super::sorted(serde_json::Value::Object(reversed))).unwrap(),
        r#"{"a":0,"b":{"a":[{"x":3,"y":2}],"z":1}}"#
    );
}

// Covers: content cut to fit keeps the session, request and choices, and
// a network approval names only the host, never the URL's path or query,
// which can carry tokens.
// Owner: push trigger (pure).
#[test]
fn content_names_the_request_and_no_secrets() {
    let network = requested(
        1,
        wire::Ask::Approval(wire::ApprovalAsk {
            source: wire::ApprovalSource::Rho,
            operation: wire::Operation::Network {
                url: Some("https://user:pw@api.example.com/x?token=secret".to_owned()),
            },
            reason: String::new(),
        }),
        None,
    );
    let due = due(&network);
    assert_eq!(due.question, "Reach api.example.com");
    let content = due.content(&"t".repeat(5000)).unwrap();
    assert_eq!(
        (
            content.session.as_str(),
            content.request.0,
            content.choices.is_some()
        ),
        ("sess-1", 1, true)
    );
    assert!(serde_json::to_vec(&content).unwrap().len() <= rho_protocol::PUSH_CONTENT_MAX_BYTES);
}
