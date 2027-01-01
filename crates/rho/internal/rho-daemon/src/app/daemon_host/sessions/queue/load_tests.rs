use pretty_assertions::assert_eq;

use super::*;
use crate::app::daemon_host::sessions::queue::{
    tests::{message, texts},
    Owner,
};

/// What the ended daemon's last turn on the session was.
enum Last {
    None,
    /// An earlier one, of no queued message.
    Other,
    /// The first message's, as far as its record says it got.
    First {
        began: bool,
    },
    /// Another message's, which read the first.
    ReadFirst,
}

// Covers: whichever moment the last daemon ended at, a message it had
// accepted waits once, unless its turn began, and runs by itself only after
// a restart; one whose turn was started and cut short runs as another turn.
// The rows of the session tell of one that is saved and not yet recorded
// (`Queue::forget_begun`, below).
// Owner: the queue's load.
#[test]
fn a_new_daemon_goes_on_with_what_the_last_one_left() {
    struct Case {
        ended: &'static str,
        run_on: bool,
        last: Last,
        waits: &'static [&'static str],
        held: bool,
        same_turn: bool,
    }
    let cases = [
        Case {
            ended: "after the yes, the turn before it still running",
            run_on: false,
            last: Last::Other,
            waits: &["first", "second"],
            held: true,
            same_turn: true,
        },
        Case {
            ended: "after its turn started, before it began",
            run_on: false,
            last: Last::First { began: false },
            waits: &["first", "second"],
            held: true,
            same_turn: false,
        },
        Case {
            ended: "after its turn began, before it left the queue",
            run_on: false,
            last: Last::First { began: true },
            waits: &["second"],
            held: true,
            same_turn: false,
        },
        Case {
            ended: "by a restart, while it waited for a slot",
            run_on: true,
            last: Last::First { began: false },
            waits: &["first", "second"],
            held: false,
            same_turn: false,
        },
        Case {
            ended: "by a kill, once the turn under way read it",
            run_on: false,
            last: Last::ReadFirst,
            waits: &["second"],
            held: true,
            same_turn: false,
        },
        Case {
            ended: "by a restart, in a session no daemon ran since",
            run_on: true,
            last: Last::None,
            waits: &["first", "second"],
            held: false,
            same_turn: true,
        },
    ];
    for case in cases {
        let messages = vec![
            message("first", Owner::Person),
            message("second", Owner::Person),
        ];
        let first = Arc::clone(&messages[0]);
        let last = match case.last {
            Last::None => None,
            Last::Other => Some(TurnRecord::starting(/*key_digest*/ None)),
            Last::ReadFirst => Some(TurnRecord {
                read_queued: vec![first.key.clone()],
                ..TurnRecord::starting(/*key_digest*/ None)
            }),
            Last::First { began } => Some(TurnRecord {
                began,
                ..TurnRecord::of_prompt(first.turn.clone(), first.key.clone())
            }),
        };
        let state = loaded(
            Saved {
                run_on: case.run_on,
                messages,
                settings: Vec::new(),
            },
            last.as_ref(),
        );
        let same_turn = state.messages[0].turn == first.turn;
        assert_eq!(
            (texts(&state.messages), state.hold.is_some(), same_turn),
            (
                case.waits.iter().map(ToString::to_string).collect(),
                case.held,
                case.same_turn
            ),
            "{}",
            case.ended
        );
    }
}
