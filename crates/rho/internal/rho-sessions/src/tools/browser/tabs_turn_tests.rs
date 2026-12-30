//! Whose turn it is with a session's tabs, the agent's or a person's, on a
//! fake browser ([`fake_browser`](crate::browser::fake_browser)).

use super::SessionTabs;
use crate::browser::config::BrowserConfig;
use crate::browser::drive::{PersonTabs as _, Refused};
use crate::browser::fake_browser::{install, OnClose};
use crate::browser::view::{Driver, ViewTab};
use crate::browser::{Browsers, SessionBrowser};
use crate::tools::browser::session_tabs;
use crate::tools::sdk_registry::ToolBundle;
use futures_util::poll;
use pretty_assertions::assert_eq;
use rho_protocol::{BrowserInput, ConnectionId};
use std::sync::Arc;
use std::time::Duration;

/// Bounds a hang; never the way a test syncs.
const TRIPWIRE: Duration = Duration::from_secs(10);

/// A session's browser, not started, and the service and home it runs in.
fn fake() -> (SessionBrowser, Arc<Browsers>, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let config = BrowserConfig {
        executable: Some(install(home.path(), OnClose::Exit)),
        ..BrowserConfig::default()
    };
    let browsers = Browsers::for_tests(home.path(), config);
    let browser = Browsers::session(Some(&browsers), &rho_sdk::SessionId::new()).unwrap();
    (browser, browsers, home)
}

// Covers: an agent call queued behind another for the session's tabs when a
// person takes over leaves the tabs to the person, and goes on once they
// hand back, told that they drove. Otherwise it acts under the person's
// hands, on refs they invalidated.
// Owner: session tabs
#[tokio::test]
async fn a_queued_agent_call_waits_out_a_person_who_took_over() {
    let (browser, browsers, _home) = fake();
    let session = SessionTabs::new(browser.clone());

    let running = session.hold().await.unwrap();
    let mut queued = Box::pin(session.hold());
    // The agent drives, so the only thing this call can wait for is the
    // tabs, and tokio's lock queues it as it is polled.
    let behind_the_call = poll!(&mut queued).is_pending();
    browser.drive_unheld(ConnectionId::new(1));
    drop(running);
    // The lock is the queued call's now. It lets go of it, for the person's
    // own action to take.
    let behind_the_person = poll!(&mut queued).is_pending();
    let persons_action = tokio::time::timeout(TRIPWIRE, session.hold_now())
        .await
        .expect("the queued call should let go of the tabs")
        .unwrap();
    drop(persons_action);
    let still_waiting = poll!(&mut queued).is_pending();
    browser.hand_back();
    let told = tokio::time::timeout(TRIPWIRE, queued)
        .await
        .expect("the call should go on once the person hands back")
        .unwrap()
        .person_drove;

    assert_eq!(
        (behind_the_call, behind_the_person, still_waiting, told),
        (true, true, true, true)
    );
    browsers.close().await;
}

// Covers: a person drives on when one of a session's tool sets shuts down
// while another lives, as in an agent rebind, and no longer once the last
// one does, as when the session unloads. Otherwise a rebind takes the
// browser from under them, or they go on driving a session that is gone.
// Owner: session tabs
#[tokio::test]
async fn a_person_drives_until_the_sessions_last_tool_set_shuts_down() {
    let (browser, browsers, _home) = fake();
    let (first, last) = (session_tabs(browser.clone()), session_tabs(browser.clone()));

    browser.take_over(ConnectionId::new(1), None).await.unwrap();
    first.shutdown().await;
    let after_first = browser.driver();
    last.shutdown().await;

    assert_eq!(
        (after_first, browser.driver()),
        (Driver::Person, Driver::Agent)
    );
    browsers.close().await;
}

// Covers: a take-over whose session closes while the browser starts is
// refused and changes nothing. Otherwise the person drives, and holds the
// browser for, a session that is gone.
// Owner: session tabs
#[tokio::test]
async fn a_take_over_whose_session_closes_as_the_browser_starts_changes_nothing() {
    let (browser, browsers, _home) = fake();
    let tools = session_tabs(browser.clone());

    let mut taking = Box::pin(browser.take_over(ConnectionId::new(1), None));
    // The browser starts in a task of its own, so this waits for it.
    let starting = poll!(&mut taking).is_pending();
    tools.shutdown().await;
    let taken = tokio::time::timeout(TRIPWIRE, taking)
        .await
        .expect("the take-over should answer");

    assert_eq!(
        (starting, taken, browser.driver(), browser.takeovers()),
        (true, Err(Refused::Closing), Driver::Agent, 0)
    );
    browsers.close().await;
}

// Covers: a person's input that waited for the tabs while another person took
// over is refused. Otherwise it lands in the next person's turn, and what it
// presses counts as theirs.
// Owner: session tabs
#[tokio::test]
async fn input_that_waited_past_the_end_of_its_turn_is_refused() {
    let (browser, browsers, _home) = fake();
    let session = SessionTabs::new(browser.clone());

    let running = session.hold().await.unwrap();
    browser.show(|view| {
        view.tabs.push(ViewTab {
            id: "tab-1".to_owned(),
            target: "target-1".into(),
            title: String::new(),
            url: String::new(),
            loading: false,
        });
    });
    browser.drive_unheld(ConnectionId::new(1));
    let input = BrowserInput::Text { text: "a".into() };
    let mut queued = Box::pin(session.input("tab-1".into(), input, browser.takeovers()));
    let is_behind_the_call = poll!(&mut queued).is_pending();
    browser.drive_unheld(ConnectionId::new(2));
    drop(running);
    let refused = tokio::time::timeout(TRIPWIRE, queued)
        .await
        .expect("the input should answer once the tabs are free");

    assert_eq!(
        (is_behind_the_call, refused.err()),
        (true, Some(Refused::NotDriver))
    );
    browsers.close().await;
}
