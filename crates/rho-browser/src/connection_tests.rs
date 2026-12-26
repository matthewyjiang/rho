//! The connection against a fake browser on the far end of real pipes.

use super::*;
use crate::cdp::browser::{GetVersion, Version};
use crate::cdp::page::LoadEventFired;
use crate::EVENT_BUFFER;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Write};
use std::time::Duration;

/// The browser's side of the pipes.
struct FakeBrowser {
    requests: BufReader<PipeReader>,
    replies: Option<PipeWriter>,
}

impl FakeBrowser {
    /// Reads the next request rho wrote. `None` means rho closed the pipe.
    fn request(&mut self) -> Option<Value> {
        let mut frame = Vec::new();
        self.requests.read_until(0, &mut frame).unwrap();
        (frame.pop() == Some(0)).then(|| serde_json::from_slice(&frame).unwrap())
    }

    fn send_frame(&mut self, frame: &[u8]) {
        let replies = self.replies.as_mut().unwrap();
        replies.write_all(frame).unwrap();
        replies.write_all(&[0]).unwrap();
    }

    fn send(&mut self, message: Value) {
        self.send_frame(message.to_string().as_bytes());
    }

    /// Plays the browser's side of an attach to `target`, which opens
    /// `session`: the attached event comes before the response.
    fn attach(&mut self, target: &str, session: &str) {
        let request = self.request().unwrap();
        assert_eq!(request["method"], "Target.attachToTarget");
        assert_eq!(
            request["params"],
            json!({ "targetId": target, "flatten": true })
        );
        self.send(json!({
            "method": "Target.attachedToTarget",
            "params": {
                "sessionId": session,
                "targetInfo": { "targetId": target, "type": "page", "title": "", "url": "about:blank" },
                "waitingForDebugger": false,
            },
        }));
        self.send(json!({ "id": request["id"], "result": { "sessionId": session } }));
    }
}

fn connect() -> (Connection, FakeBrowser) {
    let (browser_reads, to_browser) = std::io::pipe().unwrap();
    let (from_browser, browser_writes) = std::io::pipe().unwrap();
    let connection = Connection::spawn(from_browser, to_browser).unwrap();
    let browser = FakeBrowser {
        requests: BufReader::new(browser_reads),
        replies: Some(browser_writes),
    };
    (connection, browser)
}

/// Runs the fake browser's script on its own thread, since its pipe reads
/// block.
fn play(
    mut browser: FakeBrowser,
    script: impl FnOnce(&mut FakeBrowser) + Send + 'static,
) -> Script {
    Script(std::thread::spawn(move || script(&mut browser)))
}

/// The fake browser's thread. Its assertions fail the test only once it is
/// joined with [`Script::finished`].
#[must_use = "join the script so its assertions count"]
struct Script(std::thread::JoinHandle<()>);

impl Script {
    /// Waits for the script to end, and fails the test if it panicked.
    async fn finished(self) {
        let thread = self.0;
        if let Err(panic) = blocking(move || thread.join()).await {
            std::panic::resume_unwind(panic);
        }
    }
}

/// Runs `wait` on its own thread and awaits it within the test's time limit.
/// Unlike `spawn_blocking`, whose tasks the runtime waits for as it shuts
/// down, a thread that never returns leaves the test to fail at the limit
/// instead of hanging it.
async fn blocking<T: Send + 'static>(wait: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = sender.send(wait());
    });
    within(receiver)
        .await
        .expect("the waiting thread should not panic")
}

async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("the fake browser exchange should finish")
}

// Covers: responses that arrive out of order reach the call that sent each
// request, and a session's requests name the session on the wire.
// Owner: connection
#[tokio::test]
async fn overlapping_calls_pair_with_responses_by_id() {
    let (connection, browser) = connect();
    let (requests, received) = std::sync::mpsc::channel();
    let script = play(browser, move |browser| {
        browser.attach("T1", "S1");
        let first = browser.request().unwrap();
        let second = browser.request().unwrap();
        for request in [&second, &first] {
            let result = json!({ "echo": request["method"] });
            browser.send(json!({ "id": request["id"], "result": result }));
        }
        requests.send([first, second]).unwrap();
    });

    let page = within(connection.attach(&TargetId::from("T1")))
        .await
        .unwrap();
    let (browser_call, page_call) = within(async {
        tokio::join!(
            connection.call_raw("Browser.one", json!({ "n": 1 })),
            page.call_raw("Page.two", json!({})),
        )
    })
    .await;

    assert_eq!(browser_call.unwrap(), json!({ "echo": "Browser.one" }));
    assert_eq!(page_call.unwrap(), json!({ "echo": "Page.two" }));
    let mut sent = received.recv().unwrap().to_vec();
    sent.sort_by_key(|request| request["method"].as_str().map(str::to_owned));
    for request in &mut sent {
        request.as_object_mut().unwrap().remove("id");
    }
    assert_eq!(
        sent,
        vec![
            json!({ "method": "Browser.one", "params": { "n": 1 } }),
            json!({ "method": "Page.two", "params": {}, "sessionId": "S1" }),
        ]
    );
    script.finished().await;
}

// Covers: what the browser answers becomes the typed result or the matching
// error.
// Owner: connection
#[tokio::test]
async fn answers_become_results_or_errors() {
    let version = json!({
        "protocolVersion": "1.3",
        "product": "HeadlessChrome/158.0.8127.88",
        "userAgent": "Mozilla/5.0",
        "jsVersion": "15.8",
    });
    let cases = [
        (
            json!({ "result": version }),
            Ok(Version {
                protocol_version: "1.3".to_owned(),
                product: "HeadlessChrome/158.0.8127.88".to_owned(),
                user_agent: "Mozilla/5.0".to_owned(),
            }),
        ),
        (
            json!({ "error": { "code": -32601, "message": "'Browser.getVersion' wasn't found" } }),
            Err(CdpError::Protocol {
                method: "Browser.getVersion".to_owned(),
                code: -32601,
                message: "'Browser.getVersion' wasn't found".to_owned(),
            }),
        ),
        (
            json!({ "result": { "product": 7 } }),
            Err(CdpError::Decode {
                method: "Browser.getVersion".to_owned(),
                detail: serde_json::from_str::<Version>(r#"{"product":7}"#)
                    .unwrap_err()
                    .to_string(),
            }),
        ),
    ];
    for (answer, expected) in cases {
        let (connection, browser) = connect();
        let script = play(browser, move |browser| {
            let request = browser.request().unwrap();
            let mut reply = answer;
            reply["id"] = request["id"].clone();
            browser.send(reply);
        });
        assert_eq!(within(connection.call(&GetVersion {})).await, expected);
        script.finished().await;
    }
}

// Covers: half an emoji in an answer, such as in a link's name, failing the
// call, so that the page could no longer be read.
// Owner: connection
#[tokio::test]
async fn half_a_surrogate_pair_in_an_answer_still_decodes() {
    let (connection, browser) = connect();
    let script = play(browser, |browser| {
        let request = browser.request().unwrap();
        let answer = format!(
            r#"{{"id":{},"result":{{"protocolVersion":"1.3","product":"\ud83d","userAgent":""}}}}"#,
            request["id"]
        );
        browser.send_frame(answer.as_bytes());
    });
    assert_eq!(
        within(connection.call(&GetVersion {})).await,
        Ok(Version {
            protocol_version: "1.3".to_owned(),
            product: "\u{fffd}".to_owned(),
            user_agent: String::new(),
        })
    );
    script.finished().await;
}

// Covers: a session's events reach only its subscribers, and its stream ends
// when the browser detaches it, instead of waiting forever.
// Owner: connection
#[tokio::test]
async fn session_events_reach_their_session_until_it_detaches() {
    let (connection, browser) = connect();
    let (subscribed, ready) = std::sync::mpsc::channel::<()>();
    let script = play(browser, move |browser| {
        browser.attach("T1", "S1");
        ready.recv().unwrap();
        browser.send(json!({ "method": "Page.loadEventFired", "params": { "timestamp": 1.5 }, "sessionId": "S1" }));
        browser.send(json!({ "method": "Page.loadEventFired", "params": { "timestamp": 2.5 }, "sessionId": "S2" }));
        browser.send(
            json!({ "method": "Target.detachedFromTarget", "params": { "sessionId": "S1" } }),
        );
        // Nothing more reaches the browser: the later call fails before it
        // is written. The pipe stays open until the test drops the
        // connection.
        assert_eq!(browser.request(), None);
    });
    let mut browser_events = connection.events();
    let page = within(connection.attach(&TargetId::from("T1")))
        .await
        .unwrap();
    let mut page_events = page.events();
    subscribed.send(()).unwrap();

    let load = within(page_events.recv()).await.unwrap();
    assert_eq!(
        load.parse::<LoadEventFired>(),
        Some(Ok(LoadEventFired { timestamp: 1.5 }))
    );
    assert_eq!(within(page_events.recv()).await, Err(StreamEnd::Closed));
    let methods = [
        within(browser_events.recv()).await,
        within(browser_events.recv()).await,
    ]
    .map(|event| event.unwrap().method.clone());
    assert_eq!(
        methods,
        ["Target.attachedToTarget", "Target.detachedFromTarget"]
    );
    // A session that already detached has nothing left to stream.
    assert_eq!(page.events().recv().await, Err(StreamEnd::Closed));
    drop((connection, page));
    script.finished().await;
}

// Covers: a call on a session that detaches before the browser answers fails
// instead of waiting forever, and later calls on it fail at once.
// Owner: connection
#[tokio::test]
async fn a_detached_session_fails_its_calls() {
    let (connection, browser) = connect();
    let script = play(browser, |browser| {
        browser.attach("T1", "S1");
        let waiting = browser.request().unwrap();
        assert_eq!(waiting["sessionId"], "S1");
        browser.send(
            json!({ "method": "Target.detachedFromTarget", "params": { "sessionId": "S1" } }),
        );
        // Nothing more reaches the browser: the later call fails before it
        // is written. The pipe stays open until the test drops the
        // connection.
        assert_eq!(browser.request(), None);
    });
    let page = within(connection.attach(&TargetId::from("T1")))
        .await
        .unwrap();

    let detached = |method: &str| {
        Err(CdpError::Detached {
            method: method.to_owned(),
        })
    };
    assert_eq!(
        within(page.call_raw("Page.waiting", json!({}))).await,
        detached("Page.waiting")
    );
    assert_eq!(
        within(page.call_raw("Page.later", json!({}))).await,
        detached("Page.later")
    );
    drop((connection, page));
    script.finished().await;
}

// Covers: when a page's process dies, the calls Chrome leaves unanswered fail
// at once, on every session of the page, while a reload still goes out, and
// once a page shows again, all is as before. Otherwise each call hangs until its caller's limit,
// or the page cannot be brought back.
// Owner: connection
#[tokio::test]
async fn a_dead_page_fails_its_calls_until_it_loads_again() {
    let shows = |frame: &str| json!({ "method": "Page.frameNavigated", "params": { "frame": { "id": frame } }, "sessionId": "S1" });
    let (connection, browser) = connect();
    let script = play(browser, move |browser| {
        browser.attach("T1", "S1");
        let waiting = browser.request().unwrap();
        assert_eq!(waiting["method"], "Page.waiting");
        browser
            .send(json!({ "method": "Inspector.targetCrashed", "params": {}, "sessionId": "S1" }));
        browser.send(json!({
            "method": "Target.targetCrashed",
            "params": { "targetId": "T1", "status": "killed", "errorCode": 9 },
            "sessionId": "own",
        }));
        // The later calls to the dead page fail before they are written.
        browser.attach("T1", "S2");
        let reload = browser.request().unwrap();
        assert_eq!(reload["method"], "Page.reload");
        browser.send(json!({ "method": "Inspector.targetReloadedAfterCrash", "params": {}, "sessionId": "S1" }));
        browser.send(json!({ "id": reload["id"], "result": {} }));
        let asked = browser.request().unwrap();
        browser.send(json!({ "id": asked["id"], "result": { "alive": true } }));
        let asked = browser.request().unwrap();
        browser.send(shows("inner"));
        browser.send(json!({ "id": asked["id"], "result": {} }));
        let asked = browser.request().unwrap();
        browser.send(shows("T1"));
        browser.send(json!({ "id": asked["id"], "result": {} }));
        assert_eq!(browser.request(), None);
    });
    let target = TargetId::from("T1");
    let page = within(connection.attach(&target)).await.unwrap();
    let crashed = |method: &str| {
        Err(CdpError::Crashed {
            method: method.to_owned(),
        })
    };
    assert_eq!(page.crash(), None);
    assert_eq!(
        within(page.call_raw("Page.waiting", json!({}))).await,
        crashed("Page.waiting")
    );
    let other = within(connection.attach(&target)).await.unwrap();
    assert_eq!(
        within(other.call_raw("Page.later", json!({}))).await,
        crashed("Page.later")
    );
    let killed = Crash {
        status: Some("killed".to_owned()),
        code: 9,
    };
    assert_eq!(page.crash(), Some(killed.clone()));

    // It has a process again, but no page yet.
    within(page.call(&cdp::page::Reload {})).await.unwrap();
    assert_eq!(
        within(other.call_raw("Page.later", json!({}))).await,
        Ok(json!({ "alive": true }))
    );
    within(page.call_raw("Page.first", json!({})))
        .await
        .unwrap();
    assert_eq!(page.crash(), Some(killed));
    within(page.call_raw("Page.second", json!({})))
        .await
        .unwrap();
    assert_eq!(page.crash(), None);
    drop((connection, page, other));
    script.finished().await;
}

// Covers: when the pipe ends or carries garbage, waiting calls fail with the
// reason, later calls fail at once, event streams end, and whoever waits
// for the close learns the reason.
// Owner: connection
#[tokio::test]
async fn a_broken_pipe_fails_waiting_and_later_calls() {
    let cases: [(&[u8], CloseReason); 2] = [
        (b"", CloseReason::PipeClosed),
        (
            b"{\"id\": 1",
            CloseReason::Malformed(
                serde_json::from_slice::<Value>(b"{\"id\": 1")
                    .unwrap_err()
                    .to_string()
                    .into(),
            ),
        ),
    ];
    for (frame, reason) in cases {
        let (connection, browser) = connect();
        let mut events = connection.events();
        let waiting = connection.clone();
        let waiter = tokio::spawn(async move { waiting.wait_closed().await });
        let script = play(browser, move |browser| {
            browser.request().unwrap();
            if !frame.is_empty() {
                browser.send_frame(frame);
            }
            browser.replies = None;
        });
        let closed = |method: &str| CdpError::Closed {
            method: method.to_owned(),
            reason: reason.clone(),
        };

        assert_eq!(
            within(connection.call_raw("Page.waiting", json!({}))).await,
            Err(closed("Page.waiting"))
        );
        assert_eq!(
            within(connection.call_raw("Page.later", json!({}))).await,
            Err(closed("Page.later"))
        );
        assert_eq!(within(events.recv()).await, Err(StreamEnd::Closed));
        assert_eq!(within(waiter).await.unwrap(), reason);
        script.finished().await;
    }
}

// Covers: dropping the last handle closes rho's end of the pipe, which is
// what makes the browser exit.
// Owner: connection
#[tokio::test]
async fn dropping_every_handle_closes_the_pipe() {
    let (connection, mut browser) = connect();
    let page_handle = connection.clone();
    drop(connection);
    drop(page_handle);
    assert_eq!(blocking(move || browser.request()).await, None);
}

// Covers: a subscriber that stops reading is cut off with Lagged instead of
// growing without bound, and other subscribers keep their events.
// Owner: connection
#[tokio::test]
async fn a_subscriber_that_falls_behind_is_cut_off() {
    let (connection, browser) = connect();
    let mut idle = connection.events();
    let mut reading = connection.events();
    let (drained, wait_for_drain) = std::sync::mpsc::channel::<()>();
    let script = play(browser, move |browser| {
        let tick = |browser: &mut FakeBrowser, n: usize| {
            browser.send(json!({ "method": "Test.tick", "params": { "n": n } }));
        };
        // Exactly fills both queues; one more only after `reading` drains.
        for n in 0..EVENT_BUFFER {
            tick(browser, n);
        }
        wait_for_drain.recv().unwrap();
        tick(browser, EVENT_BUFFER);
    });

    for n in 0..EVENT_BUFFER {
        assert_eq!(
            within(reading.recv()).await.unwrap().params,
            json!({ "n": n })
        );
    }
    drained.send(()).unwrap();
    assert_eq!(
        within(reading.recv()).await.unwrap().params,
        json!({ "n": EVENT_BUFFER })
    );
    for n in 0..EVENT_BUFFER {
        assert_eq!(within(idle.recv()).await.unwrap().params, json!({ "n": n }));
    }
    assert_eq!(within(idle.recv()).await, Err(StreamEnd::Lagged));
    script.finished().await;
}

// Covers: for a browser rho launched, the pipe ending or failing on either
// thread, in either order, tells the process watcher and leaves closing to
// it, so calls fail with the browser's exit rather than whichever thread
// noticed first. Garbage from the browser still closes at once.
// Owner: connection
#[test]
fn a_watched_pipe_leaves_closing_to_the_watcher() {
    let io = || CloseReason::Io("Broken pipe (os error 32)".into());
    let malformed = CloseReason::Malformed("expected value".into());
    let cases = [
        (
            "closed, then the write failed",
            [CloseReason::PipeClosed, io()],
            None,
        ),
        (
            "the write failed, then closed",
            [io(), CloseReason::PipeClosed],
            None,
        ),
        (
            "malformed",
            [malformed.clone(), CloseReason::PipeClosed],
            Some(malformed),
        ),
    ];
    for (case, ended, expected) in cases {
        let (pipe_end, mut watcher) = oneshot::channel();
        let shared = Shared::new(Some(pipe_end));

        for reason in ended {
            shared.pipe_ended(reason);
        }

        let closed = match shared.register(1, &Scope::Browser, "Browser.late", Answer::ToCaller) {
            Ok(_) => None,
            Err(Reply::Closed(reason)) => Some(reason),
            Err(_) => panic!("{case}: the browser scope is always live"),
        };
        assert_eq!(closed, expected, "{case}");
        assert_ne!(
            watcher.try_recv(),
            Err(oneshot::error::TryRecvError::Empty),
            "{case}: the watcher hears the pipe ended"
        );
    }
}

// Covers: a session the browser announced just before the connection closed,
// still buffered on the reader thread, opens no route after the close, so
// subscribing to it ends at once instead of waiting forever.
// Owner: connection shared state
#[tokio::test]
async fn a_session_announced_after_close_streams_nothing() {
    let shared = Shared::new(/*pipe_end*/ None);
    shared.close(CloseReason::PipeClosed);

    shared.dispatch(shared::Incoming::Event(Event {
        method: "Target.attachedToTarget".to_owned(),
        params: json!({ "sessionId": "S1", "targetInfo": {}, "waitingForDebugger": false }),
        session: None,
    }));

    let mut events = shared.subscribe(&Scope::Session(SessionId::from("S1")));
    assert_eq!(within(events.recv()).await, Err(StreamEnd::Closed));
}

// Covers: streams dropped on a connection whose browser sends nothing, as
// when callers keep cancelling event waits, are not kept, while live ones
// still get their events.
// Owner: connection shared state
#[tokio::test]
async fn dropped_streams_are_not_kept_on_a_quiet_connection() {
    let shared = Shared::new(/*pipe_end*/ None);
    let mut live = shared.subscribe(&Scope::Browser);

    for _ in 0..100 {
        drop(shared.subscribe(&Scope::Browser));
    }

    assert_eq!(shared.subscribers(&Scope::Browser), 2);
    shared.dispatch(shared::Incoming::Event(Event {
        method: "Test.tick".to_owned(),
        params: json!({}),
        session: None,
    }));
    assert_eq!(within(live.recv()).await.unwrap().method, "Test.tick");
}
