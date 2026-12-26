use super::{Tab, Viewport};
use crate::cdp::TargetId;
use crate::Connection;
use pretty_assertions::assert_eq;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};

/// The URL [`Tab::info`] gives when the browser says `url` for the tab and
/// `frame` for the page in it.
async fn url_of(url: &'static str, mut frame: Value) -> String {
    frame["id"] = json!("F1");
    frame["loaderId"] = json!("L1");
    let (requests, to_browser) = std::io::pipe().unwrap();
    let (from_browser, mut replies) = std::io::pipe().unwrap();
    let connection = Connection::spawn(from_browser, to_browser).unwrap();
    // Not joined: the tab's dialog task keeps the pipe open until the test ends.
    // A blocking task, as the paused clock stands still while one runs, so that
    // no limit passes before a slow answer.
    tokio::task::spawn_blocking(move || {
        let target = json!({ "targetId": "T1", "type": "page", "title": "", "url": url });
        for request in BufReader::new(requests).split(0) {
            let request: Value = serde_json::from_slice(&request.unwrap()).unwrap();
            let mut send = |message: Value| {
                replies
                    .write_all(format!("{message}\0").as_bytes())
                    .unwrap();
            };
            let result = match request["method"].as_str().unwrap() {
                "Target.attachToTarget" => {
                    send(json!({
                        "method": "Target.attachedToTarget",
                        "params": {
                            "sessionId": "S1",
                            "targetInfo": target,
                            "waitingForDebugger": false,
                        },
                    }));
                    json!({ "sessionId": "S1" })
                }
                "Target.getTargetInfo" => json!({ "targetInfo": target }),
                "Page.getFrameTree" => json!({ "frameTree": { "frame": frame } }),
                _ => json!({}),
            };
            let mut reply = json!({ "id": request["id"], "result": result });
            if let Some(session) = request.get("sessionId") {
                reply["sessionId"] = session.clone();
            }
            send(reply);
        }
    });
    let viewport = Viewport {
        width: 640,
        height: 400,
    };
    let tab = Tab::adopt(&connection, &TargetId::from("T1"), viewport)
        .await
        .unwrap();
    tab.info().await.unwrap().url
}

// Covers: a tab asked just as its new page is there, when Chrome gives no URL
// for it yet, passes for one without an address, or an error page goes by
// Chrome's own address for it. An agent then reads a tab list with `()`, and an
// action is checked against no page.
// Owner: tab info
#[tokio::test(start_paused = true)]
async fn a_tab_has_the_url_of_its_page_before_the_browser_says_so() {
    const PAGE: &str = "http://site.test/page";
    let error_page = json!({ "url": "chrome-error://chromewebdata/", "unreachableUrl": PAGE });
    let cases = [
        ("a new page", "", json!({ "url": PAGE }), PAGE),
        ("a new error page", "", error_page, PAGE),
        (
            "a fragment, which only the tab's URL has",
            "http://site.test/page#part",
            json!({ "url": PAGE }),
            "http://site.test/page#part",
        ),
    ];
    for (case, url, frame, expected) in cases {
        assert_eq!(url_of(url, frame).await, expected, "{case}");
    }
}
