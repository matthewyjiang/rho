//! Watches of a fake browser's tabs
//! ([`fake_browser`](crate::browser::fake_browser)), over a protocol
//! connection.

use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_browser::{tab::Viewport, Connection};
use rho_protocol::{
    self as wire,
    methods::{BrowserFrameAck, BrowserUnwatch, BrowserWatch},
    BrowserFrameAckParams, BrowserFrameParams, BrowserUnwatchParams, BrowserViewport,
    BrowserWatchId, BrowserWatchParams, BrowserWatchResponse, Client, ConnectionId,
    DaemonNotification, ErrorCode, Notifications,
};
use tempfile::TempDir;

use super::super::{test_sessions::load_browsing, LoadedSession, Sessions};
use super::test_client::{connect, next, open_tab, Pointing, BUDGET};
use crate::{
    app::{
        daemon_host::jobs::{JobRegistry, JobStore},
        pull_requests::ScriptedForge,
    },
    browser::{
        drive::PersonTabs,
        fake_browser::{install, OnClose},
        view::BrowserState,
        Browsers, SessionBrowser,
    },
};

/// Far longer than any test runs in real time, so the browser unloads only
/// once a test moves tokio's clock past it.
const IDLE: Duration = Duration::from_secs(60 * 60);

/// A session on a fake browser, and a client connected to its daemon.
struct Watched {
    sessions: Arc<Sessions>,
    browser: SessionBrowser,
    client: Client,
    notifications: Notifications,
    loaded: Arc<LoadedSession>,
    _dirs: (TempDir, TempDir),
}

impl Watched {
    async fn new() -> Self {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let executable = install(home.path(), OnClose::Exit);
        let config =
            format!("[browser]\nexecutable = {executable:?}\nunload_idle_after = \"1h\"\n");
        std::fs::write(home.path().join("config.toml"), config).unwrap();
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let browser =
            Browsers::session(sessions.browsers.as_ref(), &rho_sdk::SessionId::new()).unwrap();
        let loaded = load_browsing(&sessions, &root, browser.clone()).await;
        let (client, notifications) = connect(&sessions).await;
        Self {
            sessions,
            browser,
            client,
            notifications,
            loaded,
            _dirs: (root, home),
        }
    }

    /// Watches tab `tab-1` in a panel of 800 by 500 pixels.
    async fn watch(&self) -> BrowserWatchResponse {
        let session = wire::SessionId::new(self.loaded.id.to_string());
        self.client
            .request::<BrowserWatch>(&BrowserWatchParams::new(session, "tab-1", 800, 500))
            .await
            .unwrap()
    }

    async fn ack(&self, watch: &BrowserWatchId, seq: u64) -> Result<(), Option<ErrorCode>> {
        self.client
            .request::<BrowserFrameAck>(&BrowserFrameAckParams::new(watch.clone(), seq))
            .await
            .map(drop)
            .map_err(|error| error.error_code())
    }

    async fn frame(&mut self) -> Option<BrowserFrameParams> {
        next(
            &mut self.notifications,
            BUDGET,
            |notification| match notification {
                DaemonNotification::BrowserFrame(frame) => Some(frame),
                _ => None,
            },
        )
        .await
    }

    async fn close(self) {
        self.sessions.browsers.as_ref().unwrap().close().await;
    }
}

// Covers: a client watching a tab is told the viewport its session's tabs
// render at, the agent's or the size of the person driving, and gets the
// tab's frames scaled to the size it asked for, the next one once it acks.
// Otherwise the panel maps clicks to the wrong place, gets frames too large
// for its link, or stops updating.
// Owner: daemon browser watches
#[tokio::test]
async fn a_watch_streams_frames_at_its_clients_size_as_it_acks() {
    let cases = [
        ("the agent drives", None, (1280, 800), (800, 500)),
        (
            "a person drives",
            Some(Viewport {
                width: 600,
                height: 1000,
            }),
            (600, 1000),
            (300, 500),
        ),
    ];
    for (case, person, viewport, size) in cases {
        let mut watched = Watched::new().await;
        let tabs: Arc<dyn PersonTabs> = Arc::new(Pointing);
        watched.browser.drive_with(Arc::downgrade(&tabs));
        if let Some(viewport) = person {
            watched
                .browser
                .take_over(ConnectionId::new(1), Some(viewport))
                .await
                .unwrap();
        }
        let _tab = open_tab(&watched.browser, "tab-1").await;

        let watch = watched.watch().await;
        // Two frames come ahead of the client's acks.
        let first = watched.frame().await;
        let second = watched.frame().await;
        watched.ack(&watch.watch, 1).await.unwrap();
        let third = watched.frame().await;

        let viewport = BrowserViewport::new(viewport.0, viewport.1);
        let shown = |frame: Option<BrowserFrameParams>| {
            frame.map(|frame| (frame.seq, (frame.width, frame.height), frame.viewport))
        };
        assert_eq!(
            (watch.viewport, [first, second, third].map(shown)),
            (
                viewport,
                [1, 2, 3].map(|seq| Some((seq, size, Some(viewport))))
            ),
            "{case}"
        );
        watched.close().await;
    }
}

/// Waits until `browser` has answered what a watch that was ended had still
/// to ask it. The browser answers calls in the order they come, so the first
/// answer here comes after that of any frame ack under way, the second after
/// that of the detach that follows it, and by the third the watch is gone.
async fn answered(browser: &Connection) {
    for _ in 0..3 {
        browser
            .call_raw("Browser.getVersion", serde_json::json!({}))
            .await
            .unwrap();
        // An answer may wake this test before the watch it woke first has
        // run; a yield runs every task that is ready.
        tokio::task::yield_now().await;
    }
}

// Covers: a watch holds the browser open past its idle unload, and once its
// client unwatches, the browser unloads when idle again. Otherwise it
// unloads under a person watching it, or stays up for no one.
// Owner: daemon browser watches
#[tokio::test]
async fn a_watch_holds_the_browser_until_its_client_unwatches() {
    let mut watched = Watched::new().await;
    let _tab = open_tab(&watched.browser, "tab-1").await;
    let connection = {
        let context = watched.browser.context().await.unwrap();
        context.connection().clone()
    };
    let mut view = watched.browser.view();
    let watch = watched.watch().await.watch;
    // The second frame is the last until an ack: the browser is quiet.
    watched.frame().await.unwrap();
    watched.frame().await.unwrap();

    tokio::time::pause();
    // timing-ok: runs on tokio's paused clock, past the idle unload's check
    tokio::time::sleep(IDLE * 2).await;
    tokio::time::resume();
    let while_watched = watched.browser.running_context().await.is_some();
    watched
        .client
        .request::<BrowserUnwatch>(&BrowserUnwatchParams::new(watch))
        .await
        .unwrap();
    answered(&connection).await;
    // Past the idle unload in one step, then on the real clock, which the
    // browser needs to exit on its own.
    tokio::time::pause();
    tokio::time::advance(IDLE * 2).await;
    tokio::time::resume();
    let unloaded = tokio::time::timeout(
        BUDGET,
        view.wait_for(|view| view.state == BrowserState::Unloaded),
    )
    .await
    .is_ok();

    assert_eq!((while_watched, unloaded), (true, true));
    watched.close().await;
}

// Covers: a tab that closes ends its watch, so the client's next ack is
// refused. Otherwise the client waits for good on a tab that is gone, and
// its watch keeps the browser open.
// Owner: daemon browser watches
#[tokio::test]
async fn a_closed_tab_ends_its_watch() {
    let mut watched = Watched::new().await;
    let tab = open_tab(&watched.browser, "tab-1").await;
    let watch = watched.watch().await.watch;
    // Two frames unacked, and acks of none: the watch asks the browser for
    // nothing more, so only the tab's close can end it.
    watched.frame().await.unwrap();
    watched.frame().await.unwrap();
    let while_open = watched.ack(&watch, 0).await;
    tab.close().await.unwrap();
    let once_closed = tokio::time::timeout(BUDGET, async {
        loop {
            // Each ack is a round trip, which lets the watch end meanwhile.
            if let Err(code) = watched.ack(&watch, 0).await {
                return code;
            }
        }
    })
    .await;

    assert_eq!(
        (while_open, once_closed.ok()),
        (Ok(()), Some(Some(ErrorCode::InvalidParams)))
    );
    watched.close().await;
}
