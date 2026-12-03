use pretty_assertions::assert_eq;

use super::*;
use crate::Replay;

// Covers: a client reads what a replay starts with from the kind and the
// two answer fields together, so it drops its held events only on a resume
// from an entry, and a field the kind does not take never changes the
// reading.
// Owner: protocol attach answer.
#[test]
fn an_answer_says_what_its_replay_starts_with() {
    let entry = EntryId::new("e");
    let other = EntryId::new("x");
    let cases = [
        ((Replay::Tail, None, None), ReplayStart::Tail),
        ((Replay::Tail, None, Some(&other)), ReplayStart::Tail),
        (
            (Replay::Tail, Some(&entry), None),
            ReplayStart::AfterEntry(&entry),
        ),
        (
            (Replay::Reset, None, None),
            ReplayStart::Reset { earlier: None },
        ),
        (
            (Replay::Reset, Some(&other), Some(&entry)),
            ReplayStart::Reset {
                earlier: Some(&entry),
            },
        ),
    ];
    for ((replay, resumed_after, earlier), expected) in cases {
        assert_eq!(
            ReplayStart::of(replay, resumed_after, earlier),
            expected,
            "{replay:?} {resumed_after:?} {earlier:?}"
        );
    }
}
