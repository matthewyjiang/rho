use pretty_assertions::assert_eq;

use super::*;

// Covers: self-echo or retroactive delivery when a conversation joins late.
// Owner: provider-independent activity clock
#[test]
fn each_conversation_hears_only_new_activity_elsewhere() {
    let mut clock = Activity::default();
    let mut linked = [
        ("one", clock.join()),
        ("two", clock.join()),
        ("three", clock.join()),
    ];
    let mut visit = |here| {
        clock.owner_request(
            linked.iter_mut().map(|(key, cursor)| (*key, cursor)),
            here,
            /*asked_ms*/ None,
            /*cutoff_ms*/ 1,
        )
    };
    assert_eq!(
        [
            visit("one"),
            visit("one"),
            visit("two"),
            visit("two"),
            visit("three")
        ],
        [false, false, true, false, true]
    );
    linked[0].1 = clock.join();
    assert!(!clock.owner_request(
        linked.iter_mut().map(|(key, cursor)| (*key, cursor)),
        "one",
        /*asked_ms*/ None,
        /*cutoff_ms*/ 2
    ));
}
