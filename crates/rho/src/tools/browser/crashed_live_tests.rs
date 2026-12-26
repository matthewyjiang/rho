//! Calls about a page whose process died, against a real
//! chrome-headless-shell. Set `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-coding-agent --lib tools::browser::crashed -- --ignored`.

use super::super::actions::live_tests::denying;
use super::super::calls::BrowserTool;
use super::super::recipient::live_tests::Fixture;
use super::super::schema::{Action, NAVIGATION_LIMIT};
use super::*;
use pretty_assertions::assert_eq;
use rho_browser::frames::FrameError;
use rho_browser::tab::{LoadError, Step, Tab};
use rho_browser::CdpError;
use rho_sdk::tool::{Tool, ToolInvocation};
use rho_sdk::ToolCallId;
use serde_json::{json, Value};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

/// Far below the limit of a call the browser leaves unanswered.
async fn soon<T>(what: impl Future<Output = T>) -> T {
    let limit = Duration::from_secs(5);
    let done = tokio::time::timeout(limit, what).await;
    done.expect("nothing should wait for a dead page")
}

async fn crash(tab: &Tab) {
    // The page dies of it, so it has no other answer.
    let died = tab.page().call_raw("Page.crash", json!({})).await;
    assert!(matches!(died, Err(CdpError::Crashed { .. })), "{died:?}");
}

/// Why a call of `action` failed, if it did.
async fn call(fixture: &Fixture, action: Action, input: Value) -> Option<ToolErrorKind> {
    let tool = BrowserTool {
        tabs: Arc::clone(&fixture.tabs),
        action,
        max_output_bytes: 50_000,
        offer: Arc::default(),
    };
    let invocation = ToolInvocation::new(ToolCallId::new(), input);
    let answer = soon(tool.call(invocation, denying())).await;
    answer.err().map(|error| error.kind())
}

// Covers: when a page's process dies, the call under way, later ones and the
// wait for its load end at once, and a reload brings the tab back. Otherwise
// the agent waits 10 s for each call, or 30 for the load, and never learns why.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_dead_page_fails_at_once_until_it_loads_again() {
    let fixture = Fixture::new(/*isolated*/ false, "/").await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let tab = held.tabs.get(None).unwrap().tab().clone();
    drop(held);

    let page = tab.page_frame().await.unwrap();
    let (left, ()) =
        soon(async { tokio::join!(page.evaluate("new Promise(() => {})"), crash(&tab)) }).await;
    assert!(matches!(left, Err(CdpError::Crashed { .. })), "{left:?}");

    let click = json!({ "target": { "type": "coordinate", "x": 50, "y": 20 } });
    let outcomes = [
        call(&fixture, Action::ReadPage, json!({})).await,
        // Before the policy is asked, which would deny it.
        call(&fixture, Action::LeftClick, click).await,
        call(&fixture, Action::ListTabs, json!({})).await,
    ];
    let failed = Some(ToolErrorKind::Execution);
    assert_eq!(outcomes, [failed, failed, None]);

    soon(tab.go(Step::Reload, NAVIGATION_LIMIT)).await.unwrap();
    assert_eq!(call(&fixture, Action::ReadPage, json!({})).await, None);

    // Its images are never answered, so it goes on loading.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let image = format!("<img src=http://{}/", silent.local_addr().unwrap());
    let loading = format!("data:text/html,<p>text{image}1>{image}2>{image}3>");
    let dies = async {
        silent.accept().await.unwrap();
        crash(&tab).await;
    };
    let (loaded, ()) =
        soon(async { tokio::join!(tab.load(&loading, NAVIGATION_LIMIT), dies) }).await;
    assert!(matches!(loaded, Err(LoadError::Crashed)), "{loaded:?}");
    fixture.browsers.close().await;
}

// Covers: when the process of a frame dies, the rest of the page still reads
// and takes clicks, a click into the frame fails at once, and a reload brings
// the frame back. Otherwise one dead advertisement holds up every read.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_dead_frame_leaves_the_rest_of_the_page_working() {
    let fixture = Fixture::new(/*isolated*/ true, "/").await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let tab = held.tabs.get(None).unwrap().tab().clone();
    drop(held);
    let frames = async || tab.frames(NAVIGATION_LIMIT).await.unwrap();
    let frame = frames().await.frames.swap_remove(1);
    let died = frame.session().call_raw("Page.crash", json!({}));
    assert!(matches!(soon(died).await, Err(CdpError::Crashed { .. })));

    let dead = soon(tab.frame_at(50.0, 120.0)).await;
    assert!(matches!(dead, Err(FrameError::Crashed(_))), "{dead:?}");
    let page = soon(tab.frame_at(50.0, 20.0)).await.unwrap();
    assert_eq!(page.frame().parent, None);
    assert_eq!(call(&fixture, Action::ReadPage, json!({})).await, None);

    soon(tab.go(Step::Reload, NAVIGATION_LIMIT)).await.unwrap();
    // The browser tells of the frame's new session on its own.
    soon(async {
        loop {
            let now = frames().await;
            if now.frames.len() == 2 && now.silent.is_empty() {
                break;
            }
        }
    })
    .await;
    fixture.browsers.close().await;
}
