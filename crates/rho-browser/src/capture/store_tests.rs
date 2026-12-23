use super::*;
use crate::cdp::{SessionId, TargetId};
use crate::{Connection, PageSession};
use pretty_assertions::assert_eq;
use serde_json::{json, Value};

/// A session on a pipe nobody answers; the store only keeps it.
fn session() -> PageSession {
    let (reader, _) = std::io::pipe().unwrap();
    let connection = Connection::spawn(reader, std::io::sink()).unwrap();
    connection.session(&TargetId::from("tab"), &SessionId::from("session"))
}

fn store() -> Store {
    Store::new(str::to_owned)
}

fn feed(store: &mut Store, events: &[(&str, Value)]) {
    let session = session();
    for (method, params) in events {
        let event = Event::new(&format!("Network.{method}"), params.clone());
        store.network_event(&event, &session, &Origin::Page);
    }
}

fn sent(id: &str, url: &str, redirect: Option<u16>) -> (&'static str, Value) {
    let mut params = json!({
        "requestId": id, "loaderId": "", "timestamp": 1.0, "wallTime": 1.0, "type": "Fetch",
        "request": { "url": url, "method": "GET", "headers": {} },
    });
    if let Some(status) = redirect {
        params["redirectResponse"] = json!({ "status": status });
        params["redirectHasExtraInfo"] = json!(true);
    }
    ("requestWillBeSent", params)
}

fn extra(method: &'static str, id: &str, value: &str) -> (&'static str, Value) {
    (
        method,
        json!({ "requestId": id, "headers": { "hop": value } }),
    )
}

// Covers: the headers really sent and received shown on the wrong hop of a
// redirect, or lost, as the browser sends them before or after the request
// they are for.
// Owner: capture store
#[test]
fn each_hop_of_a_redirect_gets_its_own_headers() {
    const SENT: &str = "requestWillBeSentExtraInfo";
    const RECEIVED: &str = "responseReceivedExtraInfo";
    let answered = (
        "responseReceived",
        json!({ "requestId": "1", "response": { "status": 200, "headers": { "seen": "less" } } }),
    );
    let orders = [
        (
            "early",
            vec![
                extra(SENT, "1", "a"),
                extra(RECEIVED, "1", "b"),
                extra(SENT, "1", "c"),
                sent("1", "/one", None),
                sent("1", "/two", Some(302)),
                extra(RECEIVED, "1", "d"),
                answered.clone(),
            ],
        ),
        (
            "late",
            vec![
                sent("1", "/one", None),
                extra(SENT, "1", "a"),
                sent("1", "/two", Some(302)),
                answered,
                extra(RECEIVED, "1", "b"),
                extra(SENT, "1", "c"),
                extra(RECEIVED, "1", "d"),
            ],
        ),
    ];
    for (order, events) in orders {
        let mut store = store();
        feed(&mut store, &events);
        let hops: Vec<_> = [1, 2]
            .map(|id| store.request(RequestId(id)).unwrap())
            .into_iter()
            .map(|hop| {
                (
                    hop.url,
                    hop.status,
                    hop.request_headers,
                    hop.response_headers,
                )
            })
            .collect();
        let header = |value: &str| vec![("hop".to_owned(), value.to_owned())];
        assert_eq!(
            hops,
            [
                ("/one".to_owned(), Some(302), header("a"), header("b")),
                ("/two".to_owned(), Some(200), header("c"), header("d")),
            ],
            "{order}"
        );
    }
}

// Covers: a page that logs or fetches without end growing rho without
// bound, or losing entries without the read saying how many; and a late
// event for a dropped request changing another.
// Owner: capture store
#[test]
fn the_oldest_go_first_and_are_counted() {
    let mut store = store();
    let count = 5_000;
    for number in 0..count {
        let message = log::Message {
            level: "log".to_owned(),
            text: format!("{number} {}", "x".repeat(200)),
            url: None,
            line: None,
            column: None,
        };
        store.message(message, &Origin::Page);
        let id = number.to_string();
        feed(&mut store, &[sent(&id, &format!("/{number}"), None)]);
    }
    feed(
        &mut store,
        &[(
            "loadingFinished",
            json!({ "requestId": "0", "timestamp": 2.0, "encodedDataLength": 9 }),
        )],
    );
    let console = store.console(0);
    let network = store.network(0);
    assert!(store.entry_bytes <= CONSOLE_BYTES && store.request_bytes <= NETWORK_BYTES);
    assert_eq!(console.dropped + console.entries.len() as u64, count);
    assert_eq!(network.dropped + network.requests.len() as u64, count);
    assert!(network
        .requests
        .iter()
        .all(|request| request.size.is_none()));
    let last = console.entries.last().unwrap();
    assert!(last.text.starts_with(&format!("{} ", count - 1)));
    assert_eq!(store.hops.len(), network.requests.len());
}

// Covers: an exception in a popup shown twice, as its window runs the page
// script twice, or two alike in one document shown once.
// Owner: capture store
#[test]
fn a_report_counts_once_for_a_window() {
    let report = |run: f64, message: &str| {
        json!({ "run": run, "kind": "exception", "message": message }).to_string()
    };
    let reports = [
        (report(0.1, "a"), true),
        (report(0.2, "a"), false),
        (report(0.1, "a"), true),
        (report(0.2, "a"), false),
        (report(0.1, "b"), true),
        (report(0.1, "b"), true),
        ("forged".to_owned(), false),
    ];
    let mut last = None;
    for (index, (text, counts)) in reports.iter().enumerate() {
        assert_eq!(Report::parse(text, &mut last).is_some(), *counts, "{index}");
    }
}
