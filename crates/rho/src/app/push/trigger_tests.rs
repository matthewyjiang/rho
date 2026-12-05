use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, InputRequestId, Resolution, SessionId};

use super::{Category, Due, Spells};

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

fn resolved(id: u64) -> wire::SessionEvent {
    wire::SessionEvent::InputResolved {
        id: InputRequestId(id),
        resolution: Resolution::Answered,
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

// Covers: a session's waiting spell starts a push once, at the first
// request a person must answer: a second request while it waits starts
// none, nor does a question a session holds (`held_by`); once every
// request is answered the spell ends, and the next request starts another.
// A request opened and answered in one change starts nothing.
// Owner: push trigger (pure).
#[test]
fn one_push_per_waiting_spell() {
    let spells = Spells::default();
    let session = session();
    let first = spells.follow(&session, &[approval(1, "cargo test\nmore")]);
    assert_eq!(
        first,
        Some(Due {
            session: session.clone(),
            request: InputRequestId(1),
            category: Category::Approval,
            question: "Run cargo test".to_owned(),
            choices: Some(vec!["Allow once".to_owned(), "Deny".to_owned()]),
        })
    );
    assert_eq!(
        [
            spells.follow(&session, &[approval(2, "ls")]),
            spells.follow(&session, &[resolved(1)]),
            spells.follow(&session, &[question(3, Some("lead"))]),
        ],
        [None, None, None]
    );
    assert!(spells.still_open(&session, InputRequestId(2)));
    assert!(!spells.still_open(&session, InputRequestId(1)));
    spells.follow(&session, &[resolved(2)]);
    let next = spells.follow(&session, &[approval(4, "make")]);
    assert_eq!(next.map(|due| due.request), Some(InputRequestId(4)));
    spells.follow(&session, &[resolved(4)]);
    assert_eq!(
        spells.follow(&session, &[approval(5, "x"), resolved(5)]),
        None
    );
    assert!(!spells.still_open(&session, InputRequestId(5)));
}

// Covers: content cut to fit keeps the session, request and choices, and
// a network approval names only the host, never the URL's path or query,
// which can carry tokens.
// Owner: push trigger (pure).
#[test]
fn content_names_the_request_and_no_secrets() {
    let spells = Spells::default();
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
    let due = spells.follow(&session(), &[network]).unwrap();
    assert_eq!(due.question, "Reach api.example.com");
    let content = due.content(&"t".repeat(5000)).unwrap();
    assert_eq!(
        (
            content.session.as_str(),
            content.request,
            content.choices.is_some()
        ),
        ("sess-1", 1, true)
    );
    assert!(serde_json::to_vec(&content).unwrap().len() <= rho_protocol::PUSH_CONTENT_MAX_BYTES);
}

// Covers: a question a session held that comes back to the person starts a
// spell as one that opened theirs does, but not while another request
// already keeps the session waiting, nor one still held; the spell then
// ends as usual when it is answered.
// Owner: push trigger (pure).
#[test]
fn a_returned_question_starts_a_spell_like_a_new_one() {
    use super::Returned;

    let spells = Spells::default();
    let session = session();
    let held = |id: u64, holder: Option<&str>| match question(id, holder) {
        wire::SessionEvent::InputRequested { request } => *request,
        _ => unreachable!(),
    };
    let (mine, still_held) = (held(1, None), held(2, Some("lead")));
    assert_eq!(
        spells.follow_returned(
            &session,
            &[Returned {
                request: &still_held
            }]
        ),
        None
    );
    let due = spells.follow_returned(&session, &[Returned { request: &mine }]);
    assert_eq!(
        due.map(|due| (due.request, due.category)),
        Some((InputRequestId(1), Category::Question))
    );
    // Another returns while the first still waits: same spell.
    let another = held(3, None);
    assert_eq!(
        spells.follow_returned(&session, &[Returned { request: &another }]),
        None
    );
    spells.follow(&session, &[resolved(1), resolved(3)]);
    assert!(!spells.still_open(&session, InputRequestId(1)));
}
