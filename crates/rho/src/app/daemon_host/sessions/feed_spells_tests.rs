use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, InputRequestId, SessionId};

use super::super::tests::idle_feed;

fn holder() -> SessionId {
    SessionId::new("holder")
}

fn starter() -> SessionId {
    SessionId::new("starter")
}

/// Question `id`, held by `held_by` or, `None`, the person's.
fn opened(id: u64, held_by: Option<SessionId>) -> wire::SessionEvent {
    let mut request = wire::InputRequest {
        id: InputRequestId(id),
        ask: wire::Ask::Question(wire::QuestionAsk {
            title: String::new(),
            reason: None,
            questions: Vec::new(),
        }),
        tool_call: None,
        timeout: None,
        asker: wire::InputAsker::Turn,
        subagent: None,
        told_starter: false,
        held_by: None,
    };
    request.set_held_by(held_by);
    wire::SessionEvent::InputRequested {
        request: Box::new(request),
    }
}

// Covers: a move of held questions starts a waiting spell, naming the
// request, exactly when it gives one back to a person not already waiting:
// not while another request waits on them, not when the question moves up
// to another session (still held), and not when nothing matched the holder.
// The spell is what push sends one notification for, so a wrong answer is a
// missed or a duplicate push.
// Owner: feed waiting spells.
#[test]
fn giving_a_held_question_back_starts_a_spell_only_if_none_is_under_way() {
    struct Case {
        name: &'static str,
        open: Vec<wire::SessionEvent>,
        from: SessionId,
        to: Option<SessionId>,
        started: Option<InputRequestId>,
    }
    let cases = [
        Case {
            name: "back to a person not waiting",
            open: vec![opened(1, Some(holder()))],
            from: holder(),
            to: None,
            started: Some(InputRequestId(1)),
        },
        Case {
            name: "back to a person already waiting on another",
            open: vec![opened(0, None), opened(1, Some(holder()))],
            from: holder(),
            to: None,
            started: None,
        },
        Case {
            name: "up to another session",
            open: vec![opened(1, Some(holder()))],
            from: holder(),
            to: Some(starter()),
            started: None,
        },
        Case {
            name: "held by someone else",
            open: vec![opened(1, Some(starter()))],
            from: holder(),
            to: None,
            started: None,
        },
    ];
    for case in cases {
        let feed = idle_feed();
        feed.publish(case.open);
        let (_, started) = feed.move_held(&[InputRequestId(1)], Some(&case.from), case.to.as_ref());
        assert_eq!(
            started.map(|request| request.id),
            case.started,
            "{}",
            case.name
        );
    }
}
