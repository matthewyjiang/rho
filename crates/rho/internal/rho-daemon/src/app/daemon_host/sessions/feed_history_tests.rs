use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, EntryId, ErrorCode, HistoryEvent};

use super::fit_message;
use crate::app::daemon_host::sessions::feed::{
    replay::surfaces_tests::{self, feed_of, CREATE},
    tests::{idle_feed, notice, saved, saved_ended, shown},
};
use rho_sessions::app::session_events::{Boundary, SavedTranscript};
use rho_sessions::session::settled_turn::TurnEnd;

fn id(entry: &str) -> EntryId {
    EntryId::new(entry)
}

/// `event`, stamped with saved entry `after`, if any.
fn stamped(event: wire::SessionEvent, after: Option<&str>) -> HistoryEvent {
    let mut page = HistoryEvent::new(event);
    page.after_entry = after.map(id);
    page
}

/// A page as a client takes it: its events, each without when it was
/// saved, and the newest entry it left out.
fn page(response: wire::SessionHistoryResponse) -> (Vec<HistoryEvent>, Option<EntryId>) {
    let events = response
        .events
        .into_iter()
        .map(|mut event| {
            event.at = None;
            event
        })
        .collect();
    (events, response.earlier)
}

// Covers: a page holds the newest whole saved entries through `through`
// that fit, at least one, stamped as a reset stamps them, and names the
// newest it left out until it reaches the start; one entry the
// conversation no longer holds is `ConversationMoved`. A client paging
// back would otherwise miss or repeat rows, or page forever.
// Owner: daemon session feed history
#[test]
fn history_pages_back_through_the_saved_entries() {
    let feed = idle_feed();
    feed.end_turn(saved(&["one", "two"]));
    feed.end_turn(saved(&["three"]));
    feed.publish([notice("live")]);
    let (two, three) = {
        let state = feed.state();
        (
            state.transcript.bytes(1, 2, /*deferral*/ None),
            state.transcript.bytes(2, 3, /*deferral*/ None),
        )
    };
    for (name, through, max_bytes, expected) in [
        (
            "the newest entry alone",
            "three/0",
            three,
            (
                vec![stamped(shown("three"), Some("two/0"))],
                Some(id("two/0")),
            ),
        ),
        (
            "none fits: still one",
            "three/0",
            1,
            (
                vec![stamped(shown("three"), Some("two/0"))],
                Some(id("two/0")),
            ),
        ),
        (
            "two entries",
            "three/0",
            two + three,
            (
                vec![
                    stamped(shown("two"), Some("one/0")),
                    stamped(shown("three"), Some("two/0")),
                ],
                Some(id("one/0")),
            ),
        ),
        (
            "the start",
            "one/0",
            u64::MAX,
            (vec![stamped(shown("one"), None)], None),
        ),
        (
            "all",
            "three/0",
            u64::MAX,
            (
                vec![
                    stamped(shown("one"), None),
                    stamped(shown("two"), Some("one/0")),
                    stamped(shown("three"), Some("two/0")),
                ],
                None,
            ),
        ),
    ] {
        let response = feed
            .history(&id(through), max_bytes, /*deferral*/ None)
            .unwrap()
            .render();
        assert_eq!(page(response), expected, "{name}");
    }
    let Err(moved) = feed.history(&id("gone/0"), u64::MAX, /*deferral*/ None) else {
        panic!("a page through an entry the conversation does not hold");
    };
    assert_eq!(moved.error_code(), Some(ErrorCode::ConversationMoved));
}

// Covers: the end of a turn is part of its last row's entry, so paging back
// an entry at a time shows each end once, where a reset shows it, also when
// the page boundary falls right after it.
// Owner: daemon session feed history
#[test]
fn paging_back_shows_each_turns_end_once() {
    let feed = idle_feed();
    feed.end_turn(saved_ended(&["one", "two"], TurnEnd::Cancelled));
    feed.end_turn(saved_ended(&["three"], TurnEnd::Failed));
    let mut through = Some(id("three/0"));
    let mut pages = Vec::new();
    while let Some(entry) = through {
        let (events, earlier) = page(
            feed.history(&entry, /*max_bytes*/ 1, /*deferral*/ None)
                .unwrap()
                .render(),
        );
        pages.push(
            events
                .into_iter()
                .map(|event| event.event)
                .collect::<Vec<_>>(),
        );
        through = earlier;
    }
    let ended = |end| wire::SessionEvent::PastTurnEnd {
        end,
        duration_ms: None,
        error: None,
    };
    assert_eq!(
        pages,
        vec![
            vec![shown("three"), ended(wire::PastEnd::Failed)],
            vec![shown("two"), ended(wire::PastEnd::Stopped)],
            vec![shown("one")],
        ]
    );
}

// Covers: a page cuts its oldest entries until the rest fits one message,
// leaving out the newest entry at a cut where several meet, and an entry
// too large for a message alone comes as a notice after the entry before
// it. A page past the limit would close the client's connection.
// Owner: daemon session feed history
#[test]
fn a_page_fits_one_message() {
    let limit = super::PAGE_LIMIT;
    let no_surfaces = SavedTranscript::default().surfaces();
    let cut = |index, entry: &str| Boundary {
        index,
        entry: id(entry),
    };
    // Entries "a", "b" and "c" of one event each; "x", which has none,
    // meets "a" where "b" starts.
    let cuts = [cut(1, "a"), cut(1, "x"), cut(2, "b")];
    let page = |sizes: [usize; 3]| {
        ["a", "b", "c"]
            .into_iter()
            .zip(sizes)
            .map(|(text, bytes)| (stamped(notice(text), None), bytes))
            .collect()
    };
    for (name, sizes, expected) in [
        (
            "all fit",
            [1, 1, 1],
            (
                vec![notice("a"), notice("b"), notice("c")],
                Some(id("before")),
            ),
        ),
        (
            "the oldest cut",
            [limit, 1, 1],
            (vec![notice("b"), notice("c")], Some(id("x"))),
        ),
        ("two cut", [1, limit, 1], (vec![notice("c")], Some(id("b")))),
    ] {
        let response = fit_message(page(sizes), &cuts, Some(id("before")), &no_surfaces);
        let events = response
            .events
            .into_iter()
            .map(|event| event.event)
            .collect();
        assert_eq!((events, response.earlier), expected, "{name}");
    }

    let alone = fit_message(page([1, 1, limit]), &cuts, None, &no_surfaces);
    assert_eq!(
        (
            alone.events.len(),
            matches!(alone.events[0].event, wire::SessionEvent::Notice { .. }),
            alone.events[0].after_entry.clone(),
            alone.earlier,
        ),
        (1, true, Some(id("b")), Some(id("b"))),
        "an entry too large alone"
    );
}

// Covers: whole surfaces count toward the one message a page is, which
// would otherwise close the client's connection: the page gives up older
// entries for them, and its newest entry goes as saved when even that is
// not enough, so a client paging back always gets it.
// Owner: daemon session feed history
#[test]
fn whole_surfaces_keep_a_page_within_one_message() {
    let limit = super::PAGE_LIMIT;
    let feed = feed_of(&[("a", CREATE), ("a", "$/n = 2"), ("a", "$/n = 3")]);
    let surfaces = feed.state().transcript.surfaces();
    // The two updates: a call that opens and closes, twice, each event an
    // entry.
    let events: Vec<_> = feed
        .state()
        .transcript
        .events_from(2)
        .map(|event| event.event)
        .collect();
    let cuts = ["a", "b", "c"].map(id);
    let cuts: Vec<_> = (1..)
        .zip(cuts)
        .map(|(index, entry)| Boundary { index, entry })
        .collect();
    // Per event of the page sent, whether it carries its surface whole.
    for (name, sizes, expected) in [
        ("room for all", [1; 4], vec![true, true, false, false]),
        (
            "no room beside the oldest",
            [limit - 8, 1, 1, 1],
            vec![true, false, false],
        ),
        (
            "no room beside the newest",
            [1, 1, 1, limit - 1],
            vec![false],
        ),
    ] {
        let page = events
            .iter()
            .zip(sizes)
            .map(|(event, bytes)| (HistoryEvent::new(event.clone()), bytes))
            .collect();
        let response = fit_message(page, &cuts, Some(id("before")), &surfaces);
        let whole: Vec<_> = response
            .events
            .iter()
            .map(|sent| {
                let (_, _, messages) = surfaces_tests::shown(&sent.event).unwrap();
                messages[0].get("createSurface").is_some()
            })
            .collect();
        let left_out = events.len() - expected.len();
        let earlier = left_out.checked_sub(1).map(|cut| cuts[cut].entry.clone());
        assert_eq!(
            (whole, response.earlier),
            (expected, earlier.or(Some(id("before")))),
            "{name}"
        );
    }
}
