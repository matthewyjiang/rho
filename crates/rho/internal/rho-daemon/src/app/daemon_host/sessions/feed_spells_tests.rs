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
    assert!(feed.begin_push(&first));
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

// Covers: a question of the bot that waits for days and keeps every tool
// approval of the chat meanwhile from the person's phone, that is pushed
// again with each, or that a turn's request keeps from the phone
// Owner: feed waiting spells.
#[test]
fn a_question_of_the_bot_holds_back_no_turn() {
    let of_bot = |id| {
        let action = wire::BotAction::StartWork(wire::BotWork::new(
            "~/shop",
            "Fix it",
            wire::PermissionMode::Bypass,
        ));
        let mut event = opened(id, None);
        if let wire::SessionEvent::InputRequested { request } = &mut event {
            request.ask = wire::Ask::Approval(wire::ApprovalAsk {
                source: wire::ApprovalSource::Rho,
                operation: wire::Operation::Bot(wire::BotApproval::new(action, None)),
                reason: String::new(),
            });
        }
        event
    };
    let answered = |id| wire::SessionEvent::InputResolved {
        id: InputRequestId(id),
        resolution: wire::Resolution::Answered,
    };
    // Both are pushed, whichever came first, and a missed push of the one
    // says nothing of the other's.
    let feed = idle_feed();
    let first = feed.publish_inputs([of_bot(9)]).unwrap();
    let turns = feed.publish_inputs([opened(10, None)]).unwrap();
    assert!(feed.begin_push(&first) && feed.begin_push(&turns));
    feed.publish_inputs([answered(9)]);
    let again = feed.publish_inputs([of_bot(11)]).unwrap();
    assert_eq!(feed.push_missed(&turns), None);
    assert_eq!(
        [&first, &turns, &again].map(|spell| feed.begin_push(spell)),
        [false, true, true]
    );

    let feed = idle_feed();
    let begun = [
        of_bot(0),
        of_bot(1),
        opened(2, None),
        opened(3, None),
        answered(2),
        answered(3),
        opened(4, None),
    ]
    .map(|event| Some(feed.publish_inputs([event])?.request.id.0));
    assert_eq!(begun, [Some(0), None, Some(2), None, None, None, Some(4)]);

    // Told of once, it isn't again as a turn's is answered in time.
    let feed = idle_feed();
    let asked = feed.publish_inputs([of_bot(0)]).unwrap();
    assert!(feed.begin_push(&asked));
    let of_turn = feed.publish_inputs([opened(1, None)]).unwrap();
    feed.publish_inputs([answered(1)]);
    assert_eq!(feed.push_missed(&of_turn), None);
}

// Covers: a spell's push is due only while that spell is under way. A
// question the person waits on (as one reopened after a restart is, for a
// moment) that goes to its holder and comes back starts a second spell on
// the same request, even once its push went; the first spell's push must
// then not go, or the person gets two notifications for one return.
// Owner: feed waiting spells.
#[test]
fn only_the_spell_under_way_is_due() {
    let feed = idle_feed();
    let first = feed
        .publish_inputs([opened(1, None)])
        .expect("the person's question starts a spell");
    assert!(feed.begin_push(&first));
    let (_, none) = feed.move_held(&[InputRequestId(1)], None, Some(&holder()));
    assert_eq!(none, None, "held: the spell ends");
    assert!(!feed.begin_push(&first));
    let (_, second) = feed.move_held(&[InputRequestId(1)], Some(&holder()), None);
    let second = second.expect("back to the person: a new spell");
    assert_eq!(
        [feed.begin_push(&first), feed.begin_push(&second)],
        [false, true]
    );
}
