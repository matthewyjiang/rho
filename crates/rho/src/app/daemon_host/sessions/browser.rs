//! A loaded session's browser, as its clients see it: each change its
//! browser tools make to the session's [`BrowserView`] becomes a
//! [`wire::SessionEvent::Browser`] on the session's feed.

use std::sync::{Arc, Weak};

use rho_protocol as wire;

use super::LoadedSession;
use crate::browser::view::{BrowserState, BrowserView};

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
        // A session whose browser tools never ran has nothing to show; one
        // whose first start failed tells it never started after all.
        if told || shown.state != BrowserState::NotStarted {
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

/// `view` as the protocol carries it. The agent drives the browser: a
/// person cannot take it over yet.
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
    wire::SessionBrowser::new(state, tabs, view.current, wire::BrowserDriver::Agent)
}

#[cfg(all(test, feature = "browser"))]
#[path = "browser_tests.rs"]
mod tests;
