use super::super::requests::NETWORK_BYTES;
use super::super::store::{Origin, Store};
use super::*;
use crate::cdp::{SessionId, TargetId};
use crate::{Connection, Event};
use pretty_assertions::assert_eq;
use serde_json::{json, Value};

// Covers: a reply that names requests which ended, or belong to the page
// before, as still missing, or misses one in a frame or a worker, or a data
// request.
// Owner: capture store
#[test]
fn only_what_has_not_ended_on_this_page_is_under_way() {
    let (reader, _) = std::io::pipe().unwrap();
    let connection = Connection::spawn(reader, std::io::sink()).unwrap();
    let session = |id: &str| connection.session(&TargetId::from(id), &SessionId::from(id));
    let (page, frame) = (session("tab"), session("frame"));
    let sent = |id: &str, kind: &str| {
        (
            "Network.requestWillBeSent",
            json!({
                "requestId": id, "loaderId": "new", "timestamp": 1.0, "wallTime": 1.0,
                "type": kind, "request": { "url": id, "method": "GET", "headers": {} },
            }),
        )
    };
    let ended = |id: &str| {
        (
            "Network.loadingFinished",
            json!({ "requestId": id, "timestamp": 2.0, "encodedDataLength": 1.0 }),
        )
    };
    let failed = |id: &str| {
        (
            "Network.loadingFailed",
            json!({ "requestId": id, "timestamp": 2.0, "errorText": "net::ERR_ABORTED" }),
        )
    };
    let mut redirected = sent("moved", "Image");
    redirected.1["redirectResponse"] = json!({ "status": 302 });
    let events: Vec<(&_, &_, (&str, Value))> = vec![
        (&page, &Origin::Page, sent("left behind", "Fetch")),
        (&page, &Origin::Page, sent("new", "Document")),
        (
            &page,
            &Origin::Page,
            (
                "Page.frameNavigated",
                json!({ "frame": { "id": "tab", "loaderId": "new", "url": "http://a.test/" } }),
            ),
        ),
        (&page, &Origin::Page, ended("new")),
        (&page, &Origin::Page, sent("picture", "Image")),
        (&page, &Origin::Page, sent("moved", "Image")),
        (&page, &Origin::Page, redirected),
        (&page, &Origin::Page, sent("refused", "Script")),
        (&page, &Origin::Page, failed("refused")),
        (&frame, &Origin::Page, sent("in the frame", "XHR")),
        (&page, &Origin::Page, sent("beacon", "Ping")),
    ];
    let mut store = Store::new(str::to_owned);
    for (session, origin, (method, params)) in events {
        let event = Event::new(method, params);
        store.event(&event, session, &mut origin.clone(), "marker", &mut None);
    }
    let open = |resource, url: &str| OpenRequest {
        resource,
        url: url.to_owned(),
    };
    assert_eq!(
        store.under_way(),
        UnderWay {
            open: vec![
                open(Resource::Image, "picture"),
                open(Resource::Image, "moved"),
                open(Resource::Data, "in the frame"),
                open(Resource::Background, "beacon"),
            ],
            newest_text: Some(RequestId(7)),
            misses_some: false,
        }
    );
    // Its requests' ends may go unseen from here on, and are never told.
    store.requests.restarted(&page);
    store.lagged(&page);
    assert!(store.under_way().misses_some, "events were lost");
    let show = |store: &mut Store, loader: &str| {
        let frame = json!({ "id": "tab", "loaderId": loader, "url": "http://b.test/" });
        let event = Event::new("Page.frameNavigated", json!({ "frame": frame }));
        store.event(&event, &page, &mut Origin::Page, "marker", &mut None);
    };
    show(&mut store, "next");
    let nothing = UnderWay {
        open: Vec::new(),
        misses_some: false,
        ..store.under_way()
    };
    assert_eq!(store.under_way(), nothing, "all of it on the page before");

    let feed = |store: &mut Store, (method, params): (&str, Value)| {
        let event = Event::new(method, params);
        store.event(&event, &page, &mut Origin::Page, "marker", &mut None);
    };
    // Pushes out every request before.
    let flood = |store: &mut Store| {
        for number in 0..2 * NETWORK_BYTES / 1000 {
            let id = format!("{number} {}", "x".repeat(1000));
            feed(store, sent(&id, "Image"));
            feed(store, ended(&id));
        }
    };
    store.lagged(&page);
    flood(&mut store);
    let missed = store.under_way().misses_some;
    assert!(
        missed,
        "events were lost, and one of the page before dropped"
    );
    show(&mut store, "last");
    feed(&mut store, sent("never ends", "Fetch"));
    flood(&mut store);
    assert!(store.under_way().misses_some, "an open one was dropped");
}
