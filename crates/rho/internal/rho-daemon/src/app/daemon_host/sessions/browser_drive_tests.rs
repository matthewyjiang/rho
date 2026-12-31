use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Weak,
};

use futures_util::future::BoxFuture;

use pretty_assertions::assert_eq;
use rho_browser::tab::Viewport;
use rho_protocol::{
    self as wire, BrowserControlDriver, BrowserControlParams, BrowserCursor, BrowserDestination,
    BrowserInput, BrowserInputParams, BrowserTabAction, BrowserViewport, BrowserViewportParams,
    ConnectionId, ErrorCode,
};
use tempfile::TempDir;

use super::super::{
    browser::watch_browser,
    test_sessions::{load_browsing, until},
    LoadedSession, Sessions,
};
use crate::app::daemon_host::jobs::{JobRegistry, JobStore};
use rho_pull_requests::ScriptedForge;
use rho_sessions::{
    agent::{AgentCapabilities, ToolCapability},
    browser::{
        config::BrowserConfig,
        drive::{PersonTabs, Refused},
        view::{BrowserState, Driver},
        Browsers, SessionBrowser,
    },
    config::Config,
    diagnostics::RuntimeDiagnostics,
    tools::sdk_registry::{AppToolSet, ToolSetOptions},
};

/// A tool set's tabs that hold none, for a session whose person's
/// actions the tests never carry out. They count the times they were
/// asked to fit the tabs to the browser's viewport.
#[derive(Default)]
struct NoTabs {
    fits: AtomicUsize,
}

impl PersonTabs for NoTabs {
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
        Box::pin(async { Ok(None) })
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn follow(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn fit(&self) -> BoxFuture<'_, ()> {
        self.fits.fetch_add(1, Ordering::Relaxed);
        Box::pin(async {})
    }
}

/// A session browser of a daemon in `home` whose browser cannot start, so
/// a test that starts one fails fast rather than download it.
fn browser_that_cannot_start(home: &TempDir) -> SessionBrowser {
    let config = BrowserConfig {
        executable: Some(home.path().join("no-browser")),
        ..BrowserConfig::default()
    };
    let browsers = Browsers::for_tests(home.path(), config);
    Browsers::session(Some(&browsers), &rho_sdk::SessionId::new()).unwrap()
}

fn sessions_in(home: &TempDir) -> Arc<Sessions> {
    Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    )
}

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

// Covers: a person's input is refused with `NotDriver` until they take the
// browser over; taking it over tells the session's clients a person
// drives; and when the connection that took it leaves, the browser goes
// back to the agent, while another connection leaving changes nothing.
// Owner: daemon browser driving.
#[tokio::test]
async fn a_person_drives_from_taking_over_until_their_connection_leaves() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = sessions_in(&home);
    let browser = browser_that_cannot_start(&home);
    let tools: Arc<dyn PersonTabs> = Arc::new(NoTabs::default());
    browser.drive_with(Arc::downgrade(&tools));
    // Shown running, as an agent's call left it, so taking over starts
    // none.
    browser.show(|view| view.state = BrowserState::Running);
    let session = load_browsing(&sessions, &root, browser).await;
    watch_browser(&session);
    let id = wire::SessionId::new(session.id.to_string());
    let (person, other) = (ConnectionId::new(1), ConnectionId::new(2));
    let input = BrowserInputParams::new(
        id.clone(),
        "tab-1",
        BrowserInput::Text { text: "hi".into() },
    );

    let refused = sessions
        .browser_input(input)
        .await
        .err()
        .and_then(|error| error.error_code());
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

    assert_eq!(
        (refused, after_other_left),
        (Some(ErrorCode::NotDriver), Some(wire::BrowserDriver::User))
    );
}

// Covers: a take-over that cannot give the person a browser changes
// nothing: a closing session, whose tabs went with its tool set, is refused
// before any browser starts, and one whose browser cannot start is refused
// with why. Otherwise a client shows a person driving a browser that is not
// there, or one nothing can drive.
// Owner: daemon browser driving.
#[tokio::test]
async fn a_take_over_that_cannot_give_a_browser_changes_nothing() {
    let cases = [
        ("whose tabs are gone", false, ErrorCode::InvalidParams),
        ("whose browser cannot start", true, ErrorCode::InternalError),
    ];
    for (case, tabs, code) in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = sessions_in(&home);
        let browser = browser_that_cannot_start(&home);
        let tools: Option<Arc<dyn PersonTabs>> = tabs.then(|| Arc::new(NoTabs::default()) as _);
        browser.drive_with(tools.as_ref().map_or_else(
            || Weak::<NoTabs>::new() as Weak<dyn PersonTabs>,
            Arc::downgrade,
        ));
        let session = load_browsing(&sessions, &root, browser.clone()).await;
        let id = wire::SessionId::new(session.id.to_string());

        let refused = sessions
            .control_browser(
                ConnectionId::new(1),
                BrowserControlParams::new(id, BrowserControlDriver::User),
            )
            .await
            .err()
            .and_then(|error| error.error_code());

        assert_eq!(
            (refused, browser.driver(), browser.view().borrow().state),
            (Some(code), Driver::Agent, BrowserState::NotStarted),
            "{case}"
        );
    }
}

/// The tools a session's agent may have, as its tool set is built.
#[derive(Clone, Copy, Debug)]
enum AgentTools {
    WithBrowser,
    WithoutBrowser,
    /// A `--no-tools` launch's.
    None,
}

// Covers: a person can take over the browser of a session whose agent has
// no browser tools, or no tools at all, as rho-ui's address bar does, since
// the session's tool set keeps its tabs either way, and the agent gets no
// browser tool from it. Otherwise such a session's browser panel refuses
// every action.
// Owner: daemon browser driving.
#[tokio::test]
async fn a_person_takes_over_whatever_tools_the_agent_has() {
    for agent in [
        AgentTools::WithBrowser,
        AgentTools::WithoutBrowser,
        AgentTools::None,
    ] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = sessions_in(&home);
        let browser = browser_that_cannot_start(&home);
        browser.show(|view| view.state = BrowserState::Running);
        let config = Config::with_test_model();
        let with = |capabilities: &[ToolCapability]| {
            AppToolSet::new(
                crate::tools::sessions::host(crate::usage::ledger(cfg!(test))),
                &config,
                RuntimeDiagnostics::new(&config, crate::usage::ledger(cfg!(test))),
                ToolSetOptions::new(AgentCapabilities::new(
                    capabilities.iter().cloned().collect(),
                ))
                .browser(Some(browser.clone())),
            )
        };
        let tools = match agent {
            AgentTools::WithBrowser => with(&[ToolCapability::ReadFile, ToolCapability::Browser]),
            AgentTools::WithoutBrowser => with(&[ToolCapability::ReadFile]),
            AgentTools::None => AppToolSet::disabled().with_person_browser(Some(browser.clone())),
        };
        let session = load_browsing(&sessions, &root, browser).await;
        let id = wire::SessionId::new(session.id.to_string());

        let taken = sessions
            .control_browser(
                ConnectionId::new(1),
                BrowserControlParams::new(id, BrowserControlDriver::User),
            )
            .await
            .map(|answer| answer.viewport)
            .map_err(|error| error.error_code());
        let offers_navigate = tools.unfiltered_names().any(|name| name == "navigate");

        assert_eq!(
            (taken, offers_navigate),
            (
                Ok(Some(BrowserViewport::new(1280, 800))),
                matches!(agent, AgentTools::WithBrowser)
            ),
            "{agent:?}"
        );
    }
}

// Covers: while an agent rebind builds a session's new tool set, the
// session runs on the old one, so when the new one fails and drops, a
// person drives the old one's tabs again; the newest live tool set's tabs
// are the ones driven. Otherwise a failed `/agent:` leaves a live session
// answering that it is closing.
// Owner: daemon browser driving.
#[tokio::test]
async fn a_person_drives_the_running_tool_sets_tabs_once_a_newer_one_drops() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = sessions_in(&home);
    let browser = browser_that_cannot_start(&home);
    browser.show(|view| view.state = BrowserState::Running);
    let running = Arc::new(NoTabs::default());
    let failed = Arc::new(NoTabs::default());
    let (running_tabs, failed_tabs): (Arc<dyn PersonTabs>, Arc<dyn PersonTabs>) =
        (running.clone(), failed.clone());
    browser.drive_with(Arc::downgrade(&running_tabs));
    browser.drive_with(Arc::downgrade(&failed_tabs));
    drop((failed_tabs, failed));
    let session = load_browsing(&sessions, &root, browser).await;
    let id = wire::SessionId::new(session.id.to_string());

    let taken = sessions
        .control_browser(
            ConnectionId::new(1),
            BrowserControlParams::new(id, BrowserControlDriver::User),
        )
        .await
        .map(|answer| answer.viewport)
        .map_err(|error| error.error_code());
    until(
        || running.fits.load(Ordering::Relaxed) == 1,
        "the take-over should fit the running tool set's tabs",
    )
    .await;

    assert_eq!(taken, Ok(Some(BrowserViewport::new(1280, 800))));
}

// Covers: the size a person's client reports sizes the session's tabs,
// clamped to the protocol's bounds, on the take-over and on each resize,
// and every answer says the size applied, so a clamp shows; a resize while
// the agent drives is refused, as is a hand-back naming a size; handing
// back, or the person's connection leaving, sizes the tabs for the agent
// again; and each change has the browser tools fit the tabs. Otherwise a
// panel smaller than the bounds maps clicks through a size the tab does
// not have, or the agent's next screenshot comes at a person's size.
// Owner: daemon browser driving.
#[tokio::test]
async fn a_persons_size_sizes_the_tabs_clamped_until_the_hand_back() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = sessions_in(&home);
    let browser = browser_that_cannot_start(&home);
    let tools = Arc::new(NoTabs::default());
    let person: Arc<dyn PersonTabs> = tools.clone();
    browser.drive_with(Arc::downgrade(&person));
    browser.show(|view| view.state = BrowserState::Running);
    let session = load_browsing(&sessions, &root, browser.clone()).await;
    let id = wire::SessionId::new(session.id.to_string());
    let connection = ConnectionId::new(1);
    let control = |driver, viewport: Option<BrowserViewport>| {
        let params = BrowserControlParams::new(id.clone(), driver);
        let params = match viewport {
            Some(viewport) => params.with_viewport(viewport),
            None => params,
        };
        let sessions = Arc::clone(&sessions);
        async move {
            sessions
                .control_browser(connection, params)
                .await
                .map(|answer| answer.viewport)
                .map_err(|error| error.error_code())
        }
    };
    let resize = |width, height| {
        let params = BrowserViewportParams::new(id.clone(), BrowserViewport::new(width, height));
        let sessions = Arc::clone(&sessions);
        async move {
            sessions
                .browser_viewport(params)
                .await
                .map(|answer| answer.viewport)
                .map_err(|error| error.error_code())
        }
    };
    let sized = |width, height| Viewport { width, height };
    let fits = || tools.fits.load(Ordering::Relaxed);

    let while_agent = resize(600, 900).await;
    let taken = control(
        BrowserControlDriver::User,
        Some(BrowserViewport::new(100, 5000)),
    )
    .await;
    let sized_at_take_over = browser.viewport();
    let resized = resize(600, 900).await;
    let sized_at_resize = browser.viewport();
    let refused_hand_back = control(
        BrowserControlDriver::Agent,
        Some(BrowserViewport::new(500, 500)),
    )
    .await;
    let handed_back = control(BrowserControlDriver::Agent, None).await;
    let sized_at_hand_back = browser.viewport();
    control(
        BrowserControlDriver::User,
        Some(BrowserViewport::new(800, 600)),
    )
    .await
    .unwrap();
    sessions.browser_connection_left(connection);
    let sized_once_left = browser.viewport();
    // A fit for each change: take-over, resize, hand-back, take-over, leave.
    until(|| fits() == 5, "each change should fit the tabs").await;

    assert_eq!(
        (
            while_agent,
            (taken, sized_at_take_over),
            (resized, sized_at_resize),
            refused_hand_back,
            (handed_back, sized_at_hand_back),
            sized_once_left,
        ),
        (
            Err(Some(ErrorCode::NotDriver)),
            (Ok(Some(BrowserViewport::new(320, 4096))), sized(320, 4096)),
            (Ok(BrowserViewport::new(600, 900)), sized(600, 900)),
            Err(Some(ErrorCode::InvalidParams)),
            (Ok(Some(BrowserViewport::new(1280, 800))), sized(1280, 800)),
            sized(1280, 800),
        )
    );
}
