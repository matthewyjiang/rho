use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol as wire;
use tempfile::TempDir;

use super::super::{
    test_sessions::{load_browsing, until},
    LoadedSession, Sessions,
};
use super::watch_browser;
use crate::{
    app::{
        daemon_host::jobs::{JobRegistry, JobStore},
        pull_requests::ScriptedForge,
    },
    browser::{
        view::{BrowserState, ViewTab},
        Browsers,
    },
};

/// The browsers the session's clients were told of, in order.
fn told(session: &LoadedSession) -> Vec<wire::SessionBrowser> {
    session
        .feed
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::Browser { browser } => Some(*browser),
            _ => None,
        })
        .collect()
}

// Covers: each change a session's browser tools make to its browser view
// reaches the session's clients as a browser event, a session whose
// browser never started tells them nothing, and one whose first start
// failed tells them so rather than leaving them at `starting`. Without it,
// a client would never learn of the browser at all.
// Owner: daemon session browser reporting.
#[tokio::test]
async fn a_sessions_browser_changes_reach_its_clients() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(
            JobStore::open_for_tests(home.path()).unwrap(),
        )),
        home.path(),
        ScriptedForge::new(),
    );
    let browser =
        Browsers::session(sessions.browsers.as_ref(), &rho_sdk::SessionId::new()).unwrap();
    let session = load_browsing(&sessions, &root, browser.clone()).await;
    watch_browser(&session);
    tokio::task::yield_now().await;
    let before = told(&session);

    browser.show(|view| view.state = BrowserState::Starting);
    until(|| told(&session).len() == 1, "the start should be told").await;
    // The first start failed.
    browser.show(|view| view.state = BrowserState::NotStarted);
    until(|| told(&session).len() == 2, "the failure should be told").await;
    browser.show(|view| {
        view.state = BrowserState::Running;
        view.tabs.push(ViewTab {
            id: "tab-1".into(),
            target: "target-1".into(),
            title: "Example Domain".into(),
            url: "https://example.com/".into(),
            loading: false,
        });
        view.current = Some("tab-1".into());
    });
    until(|| told(&session).len() == 3, "the tab should be told").await;

    assert_eq!(
        (before, told(&session)),
        (
            Vec::new(),
            vec![
                wire::SessionBrowser::new(
                    wire::BrowserState::Starting,
                    Vec::new(),
                    None,
                    wire::BrowserDriver::Agent,
                ),
                wire::SessionBrowser::new(
                    wire::BrowserState::NotStarted,
                    Vec::new(),
                    None,
                    wire::BrowserDriver::Agent,
                ),
                wire::SessionBrowser::new(
                    wire::BrowserState::Running,
                    vec![wire::BrowserTab::new(
                        "tab-1",
                        "Example Domain",
                        "https://example.com/",
                        false,
                    )],
                    Some("tab-1".into()),
                    wire::BrowserDriver::Agent,
                ),
            ],
        )
    );
}
