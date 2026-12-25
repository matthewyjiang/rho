//! Where a wait for a page goes and ends, fed the events a real
//! chrome-headless-shell 158 sent for each kind of move.

use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

const MAIN: &str = "main-frame";
const HERE: &str = "https://a.test/here";
const THERE: &str = "https://a.test/there";

fn lifecycle(frame: &str, loader: &str, name: &str) -> Event {
    Event::new(
        "Page.lifecycleEvent",
        json!({ "frameId": frame, "loaderId": loader, "name": name, "timestamp": 1.0 }),
    )
}

fn load(loader: &str) -> Event {
    lifecycle(MAIN, loader, "load")
}

fn within_document(frame: &str) -> Event {
    Event::new(
        "Page.navigatedWithinDocument",
        json!({ "frameId": frame, "url": "https://a.test/here#two", "navigationType": "fragment" }),
    )
}

fn stopped(frame: &str) -> Event {
    Event::new("Page.frameStoppedLoading", json!({ "frameId": frame }))
}

fn going(loader: &str, url: &str, kind: &str) -> Event {
    Event::new(
        "Page.frameStartedNavigating",
        json!({ "frameId": MAIN, "loaderId": loader, "url": url, "navigationType": kind }),
    )
}

fn due(delay: f64, url: &str) -> Event {
    Event::new(
        "Page.frameScheduledNavigation",
        json!({ "frameId": MAIN, "delay": delay, "url": url, "reason": "metaTagRefresh" }),
    )
}

fn cleared() -> Event {
    Event::new(
        "Page.frameClearedScheduledNavigation",
        json!({ "frameId": MAIN }),
    )
}

/// A new document begins, and shows `url`.
fn shows(loader: &str, url: &str) -> [Event; 2] {
    let frame = json!({ "id": MAIN, "loaderId": loader, "url": url });
    [
        lifecycle(MAIN, loader, "init"),
        Event::new("Page.frameNavigated", json!({ "frame": frame })),
    ]
}

fn journey(first: First) -> Journey {
    Journey::new(FrameId::from(MAIN), first)
}

fn new_page() -> First {
    First::Loader("new".to_owned())
}

fn ready(loader: &str) -> Stage {
    Stage::Ready {
        loader: loader.to_owned(),
    }
}

fn loading(loader: &str) -> Stage {
    Stage::Loading {
        loader: loader.to_owned(),
    }
}

fn coming(loader: &str, to: &str) -> Stage {
    Stage::Coming {
        loader: Some(loader.to_owned()),
        to: Some(to.to_owned()),
    }
}

// Covers: a wait that takes a frame's load, or that of the document it leaves,
// for its own; one that misses an almost idle network; a history step, which
// names no loader, ending with the document it leaves.
// Owner: page readiness
#[test]
fn a_page_is_ready_at_its_own_load_or_idle_network() {
    let own = vec![
        lifecycle(MAIN, "old", "networkAlmostIdle"),
        load("old"),
        lifecycle("child-frame", "new", "load"),
        stopped(MAIN),
        lifecycle(MAIN, "new", "init"),
        stopped(MAIN),
        lifecycle(MAIN, "new", "DOMContentLoaded"),
        load("new"),
    ];
    let idle = vec![
        lifecycle(MAIN, "new", "init"),
        lifecycle(MAIN, "new", "networkAlmostIdle"),
    ];
    let cases = [
        ("load", new_page(), &own),
        ("idle network", new_page(), &idle),
        ("history step", First::NextDocument, &own),
    ];
    for (name, first, events) in cases {
        let mut journey = journey(first);
        let ready_at = events.iter().position(|event| {
            assert_eq!(journey.take(event), None, "{name}");
            journey.stage() == ready("new")
        });
        assert_eq!(ready_at, Some(events.len() - 1), "{name}");
    }
}

// Covers: a move within the document, or a download, waited for to the limit,
// while a history step waits through the old document stopping; a second click
// of a double click, which takes the first one's place, passing for a download.
// Owner: page readiness
#[test]
fn a_navigation_may_end_with_no_new_document() {
    let start = Stage::Coming {
        loader: None,
        to: None,
    };
    let again = Stage::Coming {
        loader: Some("again".to_owned()),
        to: None,
    };
    let moved = vec![within_document("child-frame"), within_document(MAIN)];
    let download = vec![stopped("child-frame"), stopped(MAIN)];
    let twice = vec![stopped(MAIN), going("again", THERE, "differentDocument")];
    let arrived = Some(Ended::Arrived);
    let cases = [
        (
            "step within",
            First::NextDocument,
            &moved,
            (arrived.clone(), start.clone()),
        ),
        (
            "input within",
            First::Started,
            &moved,
            (arrived, start.clone()),
        ),
        (
            "input, download",
            First::Started,
            &download,
            (None, Stage::Stopped),
        ),
        ("input, twice", First::Started, &twice, (None, again)),
        (
            "step, old page stops",
            First::NextDocument,
            &download,
            (None, start),
        ),
    ];
    for (name, first, events, expected) in cases {
        let mut journey = journey(first);
        let ended = events.iter().filter_map(|event| journey.take(event)).last();
        assert_eq!((ended, journey.stage()), expected, "{name}");
    }
}

// Covers: a page that sends the tab on, taken for the last one or waited for
// after it is gone; a page that reloads itself, or only starts a download,
// holding the wait.
// Owner: page readiness
#[test]
fn a_wait_goes_on_only_to_another_page() {
    let arrived = Some(Ended::Arrived);
    let cases = [
        (
            "replaced while loading, by itself again",
            vec![going("next", HERE, "reload")],
            (None, coming("next", HERE)),
        ),
        (
            "the page that replaced it",
            [
                vec![going("next", THERE, "differentDocument"), cleared()],
                shows("next", THERE).into(),
            ]
            .concat(),
            (None, loading("next")),
        ),
        (
            "ready, then on its way",
            vec![
                going("next", THERE, "differentDocument"),
                cleared(),
                load("new"),
            ],
            (None, coming("next", THERE)),
        ),
        (
            "ready, then reloads with another query",
            vec![
                load("new"),
                going("next", "https://a.test/here?t=2#x", "differentDocument"),
            ],
            (arrived.clone(), coming("next", "https://a.test/here?t=2#x")),
        ),
        (
            "the same path at another scheme",
            vec![
                load("new"),
                going("next", "http://a.test/here", "differentDocument"),
            ],
            (None, coming("next", "http://a.test/here")),
        ),
        (
            "ready, then opens a mail program",
            vec![
                load("new"),
                going("next", "mailto:a@a.test", "differentDocument"),
            ],
            (arrived, coming("next", "mailto:a@a.test")),
        ),
        (
            "a move within the document",
            vec![
                load("new"),
                going("next", "https://a.test/here#x", "sameDocument"),
            ],
            (None, ready("new")),
        ),
        (
            "a download, which leaves the page",
            vec![
                going("next", THERE, "differentDocument"),
                load("new"),
                stopped(MAIN),
            ],
            (None, ready("new")),
        ),
        (
            "refreshes soon to another page",
            vec![load("new"), due(5.0, THERE), stopped(MAIN)],
            (
                None,
                Stage::Refresh {
                    to: THERE.to_owned(),
                },
            ),
        ),
        (
            "that refresh called off",
            vec![load("new"), due(5.0, THERE), cleared()],
            (None, ready("new")),
        ),
        (
            "refreshes later",
            vec![load("new"), due(6.0, THERE)],
            (None, ready("new")),
        ),
        (
            "refreshes itself",
            vec![load("new"), due(1.0, "https://a.test/here?t=2")],
            (None, ready("new")),
        ),
    ];
    for (name, events, expected) in cases {
        let mut journey = journey(new_page());
        for event in shows("new", HERE) {
            assert_eq!(journey.take(&event), None, "{name}");
        }
        let ended = events.iter().filter_map(|event| journey.take(event)).last();
        assert_eq!((ended, journey.stage()), expected, "{name}");
    }
}

// Covers: an error page in place of the next one passing for a page the tab
// arrived at, or the error of the page asked for named as a later one's.
// Owner: page readiness
#[test]
fn an_error_page_ends_the_wait_only_after_another_page() {
    let error = |loader: &str| {
        let frame = json!({
            "id": MAIN, "loaderId": loader, "url": "chrome-error://chromewebdata/",
            "unreachableUrl": THERE,
        });
        [
            lifecycle(MAIN, loader, "init"),
            Event::new("Page.frameNavigated", json!({ "frame": frame })),
        ]
    };
    let mut journey = journey(new_page());
    let events = [shows("new", HERE), error("next")].concat();
    let ended: Vec<_> = events
        .iter()
        .filter_map(|event| journey.take(event))
        .collect();
    let failed = Ended::NextFailed {
        from: HERE.to_owned(),
        to: THERE.to_owned(),
        loader: "next".to_owned(),
    };
    assert_eq!(ended, [failed]);

    let mut first = super::Journey::new(FrameId::from(MAIN), First::Started);
    let ended = error("first").iter().find_map(|event| first.take(event));
    assert_eq!(ended, None);
}
