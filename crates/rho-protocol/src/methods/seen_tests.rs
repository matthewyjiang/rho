use pretty_assertions::assert_eq;

use super::*;

// Covers: Done is a turn's end after the last time a person saw the
// session, compared to the millisecond, so one seen as its turn ends, or
// never ended, is not Done, and one seen while its turn ran is once it
// ends. Every client reads Done through this one rule.
// Owner: protocol wire contract.
#[test]
fn a_session_is_done_when_its_turn_ended_after_it_was_seen() {
    let cases = [
        ("never ended", SessionSeen::new(None, None), false),
        ("never ended, seen", SessionSeen::new(None, Some(5)), false),
        ("ended, never seen", SessionSeen::new(Some(5), None), true),
        (
            "seen after it ended",
            SessionSeen::new(Some(5), Some(6)),
            false,
        ),
        (
            "seen as it ended",
            SessionSeen::new(Some(5), Some(5)),
            false,
        ),
        (
            "ended after it was seen",
            SessionSeen::new(Some(6), Some(5)),
            true,
        ),
    ];
    let done: Vec<_> = cases
        .iter()
        .map(|(case, seen, _)| (*case, seen.ended_unseen()))
        .collect();
    let expected: Vec<_> = cases.iter().map(|(case, _, done)| (*case, *done)).collect();
    assert_eq!(done, expected);
}
