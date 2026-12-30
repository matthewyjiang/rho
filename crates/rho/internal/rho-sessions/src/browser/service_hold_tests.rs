//! The hold a person who drives has on the browser, a fake one
//! ([`fake_browser`](super::super::fake_browser)).

use super::super::fake_browser::{install, OnClose};
use super::*;
use futures_util::future::BoxFuture;
use pretty_assertions::assert_eq;
use rho_protocol::{BrowserCursor, BrowserInput};
use std::time::Duration;

/// Far longer than any test runs in real time, so the browser unloads only
/// once tokio's paused clock passes it.
const IDLE: Duration = Duration::from_secs(60 * 60);

/// A session's tabs, each of whose tab actions takes the session's context,
/// starting the browser if need be, as the browser tools' do.
struct Tabs(SessionBrowser);

impl PersonTabs for Tabs {
    fn input(
        &self,
        tab: String,
        _: BrowserInput,
        _: u64,
    ) -> BoxFuture<'_, Result<Option<BrowserCursor>, Refused>> {
        Box::pin(async move { Err(Refused::NoTab(tab)) })
    }

    fn navigate(&self, tab: String, _: BrowserDestination) -> BoxFuture<'_, Result<(), Refused>> {
        Box::pin(async move { Err(Refused::NoTab(tab)) })
    }

    fn tab(&self, _: BrowserTabAction) -> BoxFuture<'_, Result<Option<String>, Refused>> {
        Box::pin(async {
            let held = self.0.context().await;
            held.map(|_| None).map_err(Refused::Browser)
        })
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn fit(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn follow(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// How the person lets go of the browser.
#[derive(Clone, Copy, Debug)]
enum LetGo {
    HandBack,
    ConnectionLeaves,
    /// The session's last tool set shuts down, as when it unloads.
    SessionCloses,
}

const LET_GO: [LetGo; 3] = [
    LetGo::HandBack,
    LetGo::ConnectionLeaves,
    LetGo::SessionCloses,
];

/// A session on a fake browser, and the person who drives it.
struct Driven {
    browsers: Arc<Browsers>,
    session: SessionBrowser,
    config: Arc<Mutex<BrowserConfig>>,
    person: ConnectionId,
    tabs: Arc<dyn PersonTabs>,
    _home: tempfile::TempDir,
}

impl Driven {
    /// A session whose browser has not started.
    fn new(on_close: OnClose) -> Self {
        let home = tempfile::tempdir().unwrap();
        let config = Arc::new(Mutex::new(BrowserConfig {
            executable: Some(install(home.path(), on_close)),
            unload_idle_after: Some(IDLE),
            ..BrowserConfig::default()
        }));
        let read = Arc::clone(&config);
        let browsers = Browsers::for_daemon(
            home.path(),
            Box::new(move || Box::pin(std::future::ready(lock(&read).clone()))),
        )
        .unwrap();
        let session = Browsers::session(Some(&browsers), &SessionId::new()).unwrap();
        let tabs: Arc<dyn PersonTabs> = Arc::new(Tabs(session.clone()));
        session.drive_with(Arc::downgrade(&tabs));
        Self {
            browsers,
            session,
            config,
            person: ConnectionId::new(1),
            tabs,
            _home: home,
        }
    }

    /// Whether the session's browser runs, one that is closing excepted.
    async fn runs(&self) -> bool {
        self.session.running_context().await.is_some()
    }

    /// Whether the browser runs past its idle unload, first while the
    /// person drives, then once they `let_go`. It started on the real
    /// clock, which its pipe needs; from here only the unload's timers run.
    async fn outlasts_idle(&self, let_go: LetGo) -> (bool, bool) {
        tokio::time::pause();
        // timing-ok: runs on tokio's paused clock, past the idle unload's check
        tokio::time::sleep(IDLE * 2).await;
        let while_driven = self.runs().await;
        match let_go {
            LetGo::HandBack => self.session.hand_back(),
            LetGo::ConnectionLeaves => self.session.connection_left(self.person),
            LetGo::SessionCloses => self.session.stop_driving(&Arc::downgrade(&self.tabs)),
        }
        // timing-ok: runs on tokio's paused clock, past the idle unload's check
        tokio::time::sleep(IDLE * 2).await;
        let once_let_go = self.runs().await;
        tokio::time::resume();
        self.browsers.close().await;
        (while_driven, once_let_go)
    }
}

/// Where the browser stands as a person takes it over.
#[derive(Clone, Copy, Debug)]
enum AtTakeOver {
    Stopped,
    /// Started by an agent's call, which no longer holds it.
    Running,
}

// Covers: a person who takes the browser over holds it open, as a watch
// does, whether the take-over started it or found it running: idle unload
// cannot stop it under them, and it unloads once idle again after they hand
// it back, their connection leaves or the session closes. Otherwise the unload races a person's
// first tab (#2466), or a browser no one uses stays up.
// Owner: daemon browser service
#[tokio::test]
async fn a_person_holds_the_browser_until_they_let_go() {
    for at_take_over in [AtTakeOver::Stopped, AtTakeOver::Running] {
        for let_go in LET_GO {
            let driven = Driven::new(OnClose::Exit);
            match at_take_over {
                AtTakeOver::Stopped => {}
                AtTakeOver::Running => drop(driven.session.context().await.unwrap()),
            }
            driven.session.take_over(driven.person, None).await.unwrap();

            assert_eq!(
                driven.outlasts_idle(let_go).await,
                (true, false),
                "{at_take_over:?}, {let_go:?}"
            );
        }
    }
}

// Covers: a person who takes the browser over while an idle unload is
// closing it, its view still running, finds none to hold; they hold the
// one their next action starts, until they let go. Otherwise that one
// unloads under them (#2479).
// Owner: daemon browser service
#[tokio::test]
async fn a_person_who_takes_over_a_closing_browser_holds_the_next_one() {
    for let_go in LET_GO {
        let driven = Driven::new(OnClose::Hang);
        drop(driven.session.context().await.unwrap());
        tokio::time::pause();
        // The idle unload begins at `IDLE` and asks the browser to close,
        // which hangs until rho kills it 5 s later: a second in, it is
        // closing.
        // timing-ok: runs on tokio's paused clock, into the idle unload's close
        tokio::time::sleep(IDLE + Duration::from_secs(1)).await;
        let closing = !driven.runs().await;
        let shown = driven.session.view().borrow().state;
        driven.session.take_over(driven.person, None).await.unwrap();
        tokio::time::resume();
        driven
            .session
            .person_tab(BrowserTabAction::New)
            .await
            .unwrap();

        assert_eq!(
            ((closing, shown), driven.outlasts_idle(let_go).await),
            ((true, BrowserState::Running), (true, false)),
            "{let_go:?}"
        );
    }
}

// Covers: when `[browser]` changes while a person drives, their next action
// starts the browser it now names, and they hold that one, until they let
// go. Otherwise the hold stays on the browser that closed, and the new one
// unloads under them (#2479).
// Owner: daemon browser service
#[tokio::test]
async fn a_person_holds_the_browser_a_config_edit_moved_them_to() {
    for let_go in LET_GO {
        let driven = Driven::new(OnClose::Exit);
        driven.session.take_over(driven.person, None).await.unwrap();
        lock(&driven.config).sandbox = Some(false);
        driven
            .session
            .person_tab(BrowserTabAction::New)
            .await
            .unwrap();

        assert_eq!(
            driven.outlasts_idle(let_go).await,
            (true, false),
            "{let_go:?}"
        );
    }
}
