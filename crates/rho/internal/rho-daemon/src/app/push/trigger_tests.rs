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
// question from its first line, the lock-screen choices for its kind (an
// approval's alone: a plan approval needs a mode the push can't name, and what
// the bot asks is more than a push shows), and a fingerprint of its ask that differs for another ask.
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
    let plan = wire::Ask::PlanApproval(wire::PlanApprovalAsk {
        plan: "Ship it\nmore".to_owned(),
        modes: vec![wire::PermissionMode::Auto],
    });
    let work = wire::BotWork::new("~/shop", "Fix it", wire::PermissionMode::Bypass);
    let approval = wire::BotApproval::new(wire::BotAction::StartWork(work), None);
    let of_bot = wire::Ask::Approval(wire::ApprovalAsk {
        source: wire::ApprovalSource::Rho,
        operation: wire::Operation::Bot(approval),
        reason: "Fix it".to_owned(),
    });
    let of_bot = due(&requested(4, of_bot, /*held_by*/ None));
    assert_eq!(
        (of_bot.category, &*of_bot.question, of_bot.choices),
        (Category::Bot, "Needs you", None)
    );
    assert_eq!(
        [question(2, None), requested(3, plan, /*held_by*/ None)].map(|event| {
            let due = due(&event);
            (due.category, due.choices)
        }),
        [(Category::Question, None), (Category::Plan, None)]
    );
}

// Covers: a command or a prompt allowed from the lock screen by a person who
// isn't told that it will run again and again, or what is sent
// Owner: push trigger (pure).
#[test]
fn an_approval_says_its_reason() {
    let check = wire::Operation::RunProcess {
        program: "bash".into(),
        args: vec!["-lc".to_owned()],
        shell_command: Some("ci".to_owned()),
        cwd: "/work".into(),
    };
    let send = wire::Operation::ControlSession {
        action: wire::SessionControlAction::New,
        session: None,
        workspace: "/work".into(),
        text: Some("say hello\nand wave".to_owned()),
    };
    for (operation, question) in [
        (check, "Run ci (Every hour)"),
        (
            send,
            "Act on a session in /work (Every hour): say hello and wave",
        ),
    ] {
        let ask = wire::Ask::Approval(wire::ApprovalAsk {
            source: wire::ApprovalSource::Rho,
            operation,
            reason: "Every hour".to_owned(),
        });
        let due = due(&requested(1, ask, /*held_by*/ None));
        assert_eq!(due.question, question);
    }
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
    assert!(serde_json::to_vec(&content).unwrap().len() <= rho_protocol::PUSH_CONTENT_MAX_BYTES);
    let wire::PushContent::Request(content) = content else {
        panic!("a request's push, not {content:?}");
    };
    assert_eq!(
        (
            content.session.as_str(),
            content.request.0,
            content.choices.is_some()
        ),
        ("sess-1", 1, true)
    );
}
