use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, BrowserControlDriver, BrowserControlParams, ConnectionId};
use tempfile::TempDir;

use super::super::{
    browser::watch_browser,
    test_sessions::{load_browsing, until},
    LoadedSession, Sessions,
};
use crate::{
    app::{
        daemon_host::jobs::{JobRegistry, JobStore},
        pull_requests::ScriptedForge,
    },
    browser::Browsers,
};

/// Who drives the session's browser, as its clients were last told.
fn told_driver(session: &LoadedSession) -> Option<wire::BrowserDriver> {
    session
        .feed
        .buffered_for_tests()
        .into_iter()
        .rev()
        .find_map(|event| match event {
            wire::SessionEvent::Browser { browser } => Some(browser.driver),
            _ => None,
        })
}

// Covers: taking the browser over tells the session's clients a person
// drives, even before the browser ever started; and when the connection
// that took it leaves, the browser goes back to the agent, while another
// connection leaving changes nothing. Owner: daemon browser driving.
#[tokio::test]
async fn a_person_drives_from_taking_over_until_their_connection_leaves() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let browser =
        Browsers::session(sessions.browsers.as_ref(), &rho_sdk::SessionId::new()).unwrap();
    let session = load_browsing(&sessions, &root, browser).await;
    watch_browser(&session);
    let id = wire::SessionId::new(session.id.to_string());
    let (person, other) = (ConnectionId::new(1), ConnectionId::new(2));

    let take_over = BrowserControlParams::new(id, BrowserControlDriver::User);
    sessions.control_browser(person, take_over).await.unwrap();
    until(
        || told_driver(&session) == Some(wire::BrowserDriver::User),
        "the take-over should be told",
    )
    .await;
    sessions.browser_connection_left(other);
    tokio::task::yield_now().await;
    let after_other_left = told_driver(&session);
    sessions.browser_connection_left(person);
    until(
        || told_driver(&session) == Some(wire::BrowserDriver::Agent),
        "the hand-back should be told",
    )
    .await;

    assert_eq!(after_other_left, Some(wire::BrowserDriver::User));
}
