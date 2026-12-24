//! When a wait for a page to be ready ends, fed the events a real
//! chrome-headless-shell 158 sent for each kind of move.

use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

const MAIN: &str = "main-frame";

fn lifecycle(frame: &str, loader: &str, name: &str) -> Event {
    Event::new(
        "Page.lifecycleEvent",
        json!({ "frameId": frame, "loaderId": loader, "name": name, "timestamp": 1.0 }),
    )
}

fn within_document(frame: &str) -> Event {
    Event::new(
        "Page.navigatedWithinDocument",
        json!({ "frameId": frame, "url": "https://example.com/#two", "navigationType": "fragment" }),
    )
}

fn stopped(frame: &str) -> Event {
    Event::new("Page.frameStoppedLoading", json!({ "frameId": frame }))
}

/// The index of the event at which a wait for `ready` ends, and how.
fn ends_at(mut ready: Ready, events: &[Event]) -> Option<(usize, Effect)> {
    let frame = FrameId::from(MAIN);
    events
        .iter()
        .enumerate()
        .find_map(|(index, event)| Some((index, ready.ends(event, &frame)?)))
}

/// The index of the event at which `ready` is reached, if any.
fn ready_at(ready: Ready, events: &[Event]) -> Option<usize> {
    ends_at(ready, events).map(|(index, _)| index)
}

// Covers: a navigation waits for its own document's load, not a frame's or
// the document it leaves, and an almost idle network ends it as early.
// Owner: page readiness
#[test]
fn a_navigation_is_ready_at_its_documents_load_or_idle_network() {
    let cases = [
        (
            "load",
            vec![
                lifecycle(MAIN, "old", "networkAlmostIdle"),
                lifecycle("child-frame", "new", "load"),
                lifecycle(MAIN, "new", "init"),
                lifecycle(MAIN, "new", "DOMContentLoaded"),
                lifecycle(MAIN, "new", "load"),
            ],
            Some(4),
        ),
        (
            "idle network before a load held up by a slow request",
            vec![
                lifecycle(MAIN, "new", "init"),
                lifecycle(MAIN, "new", "DOMContentLoaded"),
                lifecycle(MAIN, "new", "networkAlmostIdle"),
            ],
            Some(2),
        ),
        (
            "still loading",
            vec![
                lifecycle(MAIN, "new", "init"),
                lifecycle(MAIN, "new", "firstPaint"),
            ],
            None,
        ),
    ];
    for (name, events, expected) in cases {
        assert_eq!(
            ready_at(Ready::of("new".to_owned()), &events),
            expected,
            "{name}"
        );
    }
}

// Covers: a back, forward or reload names no loader, so the wait follows
// the next document from its `init`, and a move within the document ends
// it at once.
// Owner: page readiness
#[test]
fn a_history_step_is_ready_at_the_next_documents_load_or_a_move_within_it() {
    let cases = [
        (
            "new document",
            vec![
                lifecycle(MAIN, "old", "networkAlmostIdle"),
                lifecycle(MAIN, "old", "load"),
                lifecycle(MAIN, "next", "init"),
                lifecycle(MAIN, "next", "DOMContentLoaded"),
                lifecycle(MAIN, "next", "load"),
            ],
            Some(4),
        ),
        (
            "within the document",
            vec![within_document("child-frame"), within_document(MAIN)],
            Some(1),
        ),
    ];
    for (name, events, expected) in cases {
        assert_eq!(
            ready_at(Ready::next_document(), &events),
            expected,
            "{name}"
        );
    }
}

// Covers: a navigation an input started ends when the frame stops loading
// before a new document begins, as a download does, while a history step
// waits through the old document stopping for the next one.
// Owner: page readiness
#[test]
fn only_a_started_navigation_ends_when_loading_stops_with_no_new_document() {
    let download = vec![stopped("child-frame"), stopped(MAIN)];
    let leaving = vec![
        stopped(MAIN),
        lifecycle(MAIN, "next", "init"),
        stopped(MAIN),
        lifecycle(MAIN, "next", "load"),
    ];
    let cases = [
        (
            "started, download",
            Ready::started(),
            &download,
            Some((1, Effect::Stopped)),
        ),
        (
            "history step, download",
            Ready::next_document(),
            &download,
            None,
        ),
        (
            "history step, new document",
            Ready::next_document(),
            &leaving,
            Some((3, Effect::Navigated)),
        ),
    ];
    for (name, ready, events, expected) in cases {
        assert_eq!(ends_at(ready, events), expected, "{name}");
    }
}
