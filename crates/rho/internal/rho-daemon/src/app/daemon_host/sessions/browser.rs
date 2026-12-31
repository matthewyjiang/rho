//! The browser service the daemon's sessions share ([`service`]), and a
//! loaded session's browser as its clients see it: each change its browser
//! tools make to the session's [`BrowserView`] becomes a
//! [`wire::SessionEvent::Browser`] on the session's feed.

use std::{
    path::Path,
    sync::{Arc, Weak},
};

use rho_protocol as wire;

use super::{ConfigStore, LoadedSession};
use rho_sessions::browser::{
    view::{BrowserState, BrowserView, Driver},
    Browsers,
};

/// The browser service of the daemon of `rho_home`, if this build has one,
/// which reads `[browser]` from `settings` as they stand when it asks.
pub(super) fn service(rho_home: &Path, settings: &Arc<ConfigStore>) -> Option<Arc<Browsers>> {
    let settings = Arc::clone(settings);
    Browsers::for_daemon(
        rho_home,
        Box::new(move || {
            let settings = Arc::clone(&settings);
            Box::pin(async move {
                // A config that never loaded leaves the defaults; one that
                // stopped loading keeps its last good values.
                settings
                    .agent_config()
                    .await
                    .map(|config| config.browser.clone())
                    .unwrap_or_default()
            })
        }),
    )
}

/// Starts reporting `session`'s browser, if the daemon has one. Call once,
/// as the session is added.
pub(super) fn watch_browser(session: &Arc<LoadedSession>) {
    if let Some(browser) = &session.browser {
        tokio::spawn(watch(Arc::downgrade(session), browser.view()));
    }
}

/// Reports `view` each time it changes, until the session is gone: the
/// view ends with the session and its tools. Holds the session weakly, so
/// it never keeps one loaded.
async fn watch(session: Weak<LoadedSession>, mut view: tokio::sync::watch::Receiver<BrowserView>) {
    let mut told = false;
    loop {
        let shown = view.borrow_and_update().clone();
        // A session whose browser tools never ran, and that nobody took
        // over, has nothing to show; one whose first start failed tells it
        // never started after all.
        if told || shown != BrowserView::default() {
            let Some(session) = session.upgrade() else {
                return;
            };
            session.feed.update_browser(wire_browser(shown));
            told = true;
        }
        if view.changed().await.is_err() {
            return;
        }
    }
}

/// `view` as the protocol carries it.
fn wire_browser(view: BrowserView) -> wire::SessionBrowser {
    let state = match view.state {
        BrowserState::NotStarted => wire::BrowserState::NotStarted,
        BrowserState::Starting => wire::BrowserState::Starting,
        BrowserState::Running => wire::BrowserState::Running,
        BrowserState::Unloaded => wire::BrowserState::Unloaded,
        BrowserState::Crashed => wire::BrowserState::Crashed,
    };
    let tabs = view
        .tabs
        .into_iter()
        .map(|tab| wire::BrowserTab::new(tab.id, tab.title, tab.url, tab.loading))
        .collect();
    let driver = match view.driver {
        Driver::Agent => wire::BrowserDriver::Agent,
        Driver::Person => wire::BrowserDriver::User,
    };
    wire::SessionBrowser::new(state, tabs, view.current, driver)
}

#[cfg(all(test, feature = "browser"))]
#[path = "browser_tests.rs"]
mod tests;
