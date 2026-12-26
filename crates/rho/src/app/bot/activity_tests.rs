use pretty_assertions::assert_eq;

use super::*;

// Covers: a second visit hiding activity from a queued request, or a
// conversation hearing itself or activity from before it joined.
// Owner: provider-independent activity clock
#[test]
fn each_conversation_hears_only_new_activity_elsewhere() {
    let mut clock = Activity::default();
    let mut linked = [
        ("one", clock.join()),
        ("two", clock.join()),
        ("three", clock.join()),
    ];
    let mut visit = |here, asked, cutoff| {
        clock.owner_request(
            linked.iter_mut().map(|(key, cursor)| (*key, cursor)),
            here,
            Request {
                scope: (),
                asked_ms: Some(asked),
                cutoff_ms: cutoff,
                oldest_eligible_ms: 0,
            },
        )
    };
    assert_eq!(
        [
            visit("one", 1, 1),
            visit("one", 3, 3),
            visit("two", 2, 4),
            visit("two", 5, 5),
            visit("two", 6, 6),
            visit("three", 7, 7),
        ],
        [false, false, true, true, false, true]
    );
    linked[0].1 = clock.join();
    assert!(!clock.owner_request(
        linked.iter_mut().map(|(key, cursor)| (*key, cursor)),
        "one",
        Request {
            scope: (),
            asked_ms: None,
            cutoff_ms: 8,
            oldest_eligible_ms: 0
        },
    ));
}

// Covers: compacting an old thread mark erasing a still-linked main-channel mark.
// Owner: provider-independent activity clock
#[test]
fn forgetting_one_scope_preserves_another_at_the_same_boundary() {
    let mut clock = Activity::default();
    let mut linked = [("a", clock.join()), ("b", clock.join())];
    for (scope, cutoff) in [("main", 1), ("thread", 1), ("thread", 2), ("thread", 9)] {
        assert!(!clock.owner_request(
            linked.iter_mut().map(|(key, cursor)| (*key, cursor)),
            "a",
            Request {
                scope,
                asked_ms: None,
                cutoff_ms: cutoff,
                oldest_eligible_ms: cutoff - 2
            },
        ));
    }
    linked[0].1.forget_source("thread");
    assert!(clock.owner_request(
        linked.iter_mut().map(|(key, cursor)| (*key, cursor)),
        "b",
        Request {
            scope: "main",
            asked_ms: None,
            cutoff_ms: 10,
            oldest_eligible_ms: 8
        },
    ));
}
