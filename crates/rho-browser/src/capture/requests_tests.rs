use super::*;
use crate::capture::console::CONSOLE_BYTES;
use crate::capture::store::Store;
use crate::cdp::{SessionId, TargetId};
use crate::Connection;
use pretty_assertions::assert_eq;
use serde_json::{json, Value};

/// A store, and a session for its events on a pipe nobody answers.
struct Fed {
    store: Store,
    session: PageSession,
}

impl Fed {
    fn new() -> Self {
        let (reader, _) = std::io::pipe().unwrap();
        let connection = Connection::spawn(reader, std::io::sink()).unwrap();
        Self {
            store: Store::new(str::to_owned),
            session: connection.session(&TargetId::from("tab"), &SessionId::from("session")),
        }
    }

    fn feed(&mut self, origin: &Origin, method: &str, params: Value) {
        let event = Event::new(method, params);
        self.store
            .event(&event, &self.session, origin, "marker", &mut None);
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
    ("Network.requestWillBeSent", params)
}

const SENT: &str = "Network.requestWillBeSentExtraInfo";
const RECEIVED: &str = "Network.responseReceivedExtraInfo";

fn extra(method: &'static str, id: &str, value: &str) -> (&'static str, Value) {
    let params = json!({ "requestId": id, "headers": { "hop": value } });
    (method, params)
}

// Covers: the headers really sent and received shown on the wrong hop of a
// redirect, or lost, as the browser sends them before or after the request
// they are for.
// Owner: capture store
#[test]
fn each_hop_of_a_redirect_gets_its_own_headers() {
    let answered = (
        "Network.responseReceived",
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
        let mut fed = Fed::new();
        for (method, params) in events {
            fed.feed(&Origin::Page, method, params);
        }
        let hops = [1, 2].map(|id| {
            let hop = fed.store.request(RequestId(id)).unwrap();
            (
                hop.url,
                hop.status,
                hop.request_headers,
                hop.response_headers,
            )
        });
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

// Covers: a page that logs, fetches or navigates without end growing rho
// without bound, whichever part of an entry it makes long; entries dropped
// without the read saying how many; and a late event for a dropped request
// changing another, or staying for good.
// Owner: capture store
#[test]
fn what_a_tab_keeps_is_bounded_and_the_rest_is_counted() {
    let mut fed = Fed::new();
    let count: u64 = 3_000;
    let long = "x".repeat(100_000);
    let worker = Origin::Worker(super::bounded(long.clone(), 1024, str::to_owned));
    for number in 0..count {
        let origin = if number % 2 == 0 {
            &Origin::Page
        } else {
            &worker
        };
        let text = format!("{number} {}", "y".repeat(200));
        let message = json!({ "message": { "level": "log", "text": text } });
        fed.feed(origin, "Console.messageAdded", message);
        let id = number.to_string();
        let (method, params) = sent(&id, &format!("/{number}"), None);
        fed.feed(origin, method, params);
        let failed = json!({ "requestId": id, "timestamp": 2.0, "errorText": long });
        fed.feed(origin, "Network.loadingFailed", failed);
        let frame = json!({ "frame": { "id": "f", "loaderId": id, "url": "/" } });
        fed.feed(&Origin::Page, "Page.frameNavigated", frame);
    }
    for number in 0..count {
        let (method, params) = extra(SENT, &number.to_string(), &long);
        fed.feed(&Origin::Page, method, params);
    }
    let console = fed.store.console(0);
    let network = fed.store.network(0);
    assert_eq!(console.dropped + console.entries.len() as u64, count);
    assert_eq!(network.dropped + network.requests.len() as u64, count);
    let text: usize = console.entries.iter().map(|entry| entry.text.len()).sum();
    assert!(text <= CONSOLE_BYTES);
    // Only what a kept request or entry belongs to, and the current one.
    assert!(console.documents.len() <= console.entries.len() + network.requests.len() + 1);
    let requests = &fed.store.requests;
    assert!(requests.bytes <= NETWORK_BYTES && requests.early_bytes <= EARLY_BYTES);
    assert_eq!(requests.hops.len(), requests.kept.len());
    let counted: usize = requests.kept.iter().map(Request::bytes).sum();
    assert_eq!(requests.bytes, counted);
}
