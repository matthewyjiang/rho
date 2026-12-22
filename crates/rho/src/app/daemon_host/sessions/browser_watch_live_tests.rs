//! Watches of a real chrome-headless-shell's tabs, over a protocol
//! connection. Set `RHO_BROWSER_EXECUTABLE` to one and run with
//! `--include-ignored`.

use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, methods::BrowserWatch, BrowserCursor, BrowserCursorParams, BrowserInput,
    BrowserModifiers, BrowserMouseAction, BrowserWatchParams, ConnectionId, DaemonNotification,
};
use tempfile::TempDir;

use super::super::{test_sessions::load_browsing, Sessions};
use super::test_client::{connect, next, open_tab, Pointing, BUDGET};
use crate::{
    app::{
        daemon_host::jobs::{JobRegistry, JobStore},
        pull_requests::ScriptedForge,
    },
    browser::{drive::PersonTabs, view::Driver, Browsers},
};

fn cursor(notification: DaemonNotification) -> Option<BrowserCursorParams> {
    match notification {
        DaemonNotification::BrowserCursor(cursor) => Some(cursor),
        _ => None,
    }
}

/// A page that draws a frame each time the browser does.
const ANIMATED: &str = "data:text/html,<style>@keyframes s{to{transform:rotate(1turn)}}\
    div{width:300px;height:300px;background:linear-gradient(red,blue);\
    animation:s 1s linear infinite}</style><div></div>";

// Covers: while a person drives, a client watching the tab under their
// pointer gets the page's cursor after their input, over its connection,
// a watch of the tab that starts later gets it at once, and a watch of
// another tab gets none. Otherwise the client never learns the cursor to
// show over the frame, a second window shows none until the pointer moves
// again, or a tab shows the cursor of the pointer over another.
// Owner: daemon browser watches
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_watch_sends_the_cursor_under_the_persons_pointer() {
    let executable = std::env::var("RHO_BROWSER_EXECUTABLE")
        .expect("needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE");
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    std::fs::write(
        home.path().join("config.toml"),
        format!("[browser]\nexecutable = {executable:?}\n"),
    )
    .unwrap();
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let browser =
        Browsers::session(sessions.browsers.as_ref(), &rho_sdk::SessionId::new()).unwrap();
    let tabs: Arc<dyn PersonTabs> = Arc::new(Pointing);
    browser.drive_with(Arc::downgrade(&tabs));
    let loaded = load_browsing(&sessions, &root, browser.clone()).await;
    let session = wire::SessionId::new(loaded.id.to_string());
    let (client, mut notifications) = connect(&sessions).await;
    let watch = |tab: &str| {
        let params = BrowserWatchParams::new(session.clone(), tab, 800, 900);
        let client = &client;
        async move { client.request::<BrowserWatch>(&params).await.unwrap().watch }
    };

    for id in ["tab-1", "tab-2"] {
        let tab = open_tab(&browser, id).await;
        tab.load(ANIMATED, BUDGET).await.unwrap();
    }
    let first = watch("tab-1").await;
    let _elsewhere = watch("tab-2").await;
    browser.control(Driver::Person, ConnectionId::new(1));
    let moved = BrowserInput::Mouse {
        action: BrowserMouseAction::Moved,
        x: 10.0,
        y: 10.0,
        button: None,
        clicks: 0,
        modifiers: BrowserModifiers::NONE,
    };
    browser.person_input("tab-1".into(), moved).await.unwrap();
    let pointed = next(&mut notifications, BUDGET, cursor).await;
    let second = watch("tab-1").await;
    // Every cursor up to the late watch's.
    let mut late = Vec::new();
    while let Some(sent) = next(&mut notifications, BUDGET, cursor).await {
        let done = sent.watch == second;
        late.push(sent);
        if done {
            break;
        }
    }

    assert_eq!(
        (pointed, late),
        (
            Some(BrowserCursorParams::new(first, BrowserCursor::Pointer)),
            vec![BrowserCursorParams::new(second, BrowserCursor::Pointer)],
        )
    );
    sessions.browsers.as_ref().unwrap().close().await;
}
