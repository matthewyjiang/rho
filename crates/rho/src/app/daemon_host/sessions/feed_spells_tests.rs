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
            started.map(|spell| spell.request.id),
            case.started,
            "{}",
            case.name
        );
    }
}

// Covers: a push that reached no device ends its spell, so a request that
// opened meanwhile, or else the next one, starts another; one whose push
// was lost never does again, and only the last spell's push counts. A miss
// leaves the person unaware of later requests, or tells them twice of one.
// Owner: feed waiting spells.
#[test]
fn a_push_that_reached_no_device_ends_its_spell() {
    let feed = idle_feed();
    let begun_by = |spell: &Option<super::Spell>| spell.as_ref().map(|spell| spell.request.id.0);
    let open = |id| feed.publish_inputs([opened(id, None)]);
    let resolve = |id| {
        feed.publish_inputs([wire::SessionEvent::InputResolved {
            id: InputRequestId(id),
            resolution: wire::Resolution::Withdrawn,
        }])
    };

    let first = open(1).expect("the person begins to wait");
    let held_back = open(2);
    let second = feed.push_missed(&first);
    let again = feed.push_missed(&first);
    assert_eq!(
        [&held_back, &second, &again].map(begun_by),
        [None, Some(2), None]
    );

    // 2 is answered while its push is sent; 1, lost, still waits.
    let answered = resolve(2);
    let only_lost_left = feed.push_missed(&second.unwrap());
    let third = open(3);
    assert_eq!(
        [&answered, &only_lost_left, &third].map(begun_by),
        [None, None, Some(3)]
    );

    // 3 goes to a session within its grace period, and comes back.
    let to_holder = feed
        .move_held(&[InputRequestId(3)], None, Some(&holder()))
        .1;
    let no_one_told = feed.push_missed(&third.unwrap());
    let back = feed
        .move_held(&[InputRequestId(3)], Some(&holder()), None)
        .1;
    assert_eq!(
        [&to_holder, &no_one_told, &back].map(begun_by),
        [None, None, Some(3)]
    );
}

// Covers: a spell's push is due only while that spell is under way. A
// question the person waits on (as one reopened after a restart is, for a
// moment) that goes to its holder and comes back within the grace period
// starts a second spell on the same request; the first spell's push must
// then not go, or the person gets two notifications for one question.
// Owner: feed waiting spells.
#[test]
fn only_the_spell_under_way_is_due() {
    let feed = idle_feed();
    let first = feed
        .publish_inputs([opened(1, None)])
        .expect("the person's question starts a spell");
    assert!(feed.spell_waits(&first));
    let (_, none) = feed.move_held(&[InputRequestId(1)], None, Some(&holder()));
    assert_eq!(none, None, "held: the spell ends");
    assert!(!feed.spell_waits(&first));
    let (_, second) = feed.move_held(&[InputRequestId(1)], Some(&holder()), None);
    let second = second.expect("back to the person: a new spell");
    assert_eq!(
        [feed.spell_waits(&first), feed.spell_waits(&second)],
        [false, true]
    );
}
