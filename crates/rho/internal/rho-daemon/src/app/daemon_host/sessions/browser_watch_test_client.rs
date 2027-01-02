//! A client watching a session's tabs over a protocol connection, as the
//! browser watch tests use it.

use std::{sync::Arc, time::Duration};

use futures_util::future::BoxFuture;
use rho_browser::tab::Tab;
use rho_protocol::{
    self as wire, BrowserCursor, BrowserDestination, BrowserFrameAckParams,
    BrowserFrameAckResponse, BrowserInput, BrowserRelay, BrowserTabAction, BrowserUnwatchParams,
    BrowserUnwatchResponse, BrowserWatchParams, BrowserWatchResponse, BuildId, Client, ClientHello,
    ClientInfo, DaemonInfo, DaemonNotification, DaemonStatus, Notifications, RestartCost, RpcError,
    Service, SettingsService,
};

use super::super::Sessions;
use rho_sessions::browser::{
    drive::{PersonTabs, Refused},
    view::ViewTab,
    SessionBrowser,
};

/// Bounds each wait on the browser; never the way the test syncs.
pub(super) const BUDGET: Duration = Duration::from_secs(10);

/// Serves the browser watch methods as the daemon does, from `Sessions`.
struct Watching(Arc<Sessions>);

impl Service for Watching {
    fn refused_newer(&self, _: wire::ProtocolVersion) -> RestartCost {
        RestartCost {
            in_progress: 0,
            clients: 0,
        }
    }

    fn skewed(&self, _: &ClientInfo, _: &BuildId) -> RestartCost {
        RestartCost {
            in_progress: 0,
            clients: 0,
        }
    }

    fn identity(&self) -> rho_protocol::DaemonIdentity {
        rho_protocol::DaemonIdentity::new(
            rho_protocol::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
            "test",
        )
    }

    async fn status(&self) -> DaemonStatus {
        unreachable!("the test asks no status")
    }

    async fn stop(&self) {}

    async fn restart(&self) {}

    async fn list_jobs(&self) -> wire::JobListResponse {
        unreachable!("the test lists no jobs")
    }

    async fn watch_browser(
        &self,
        params: BrowserWatchParams,
    ) -> Result<(BrowserWatchResponse, BrowserRelay), RpcError> {
        self.0.watch_browser(params).await
    }

    async fn ack_browser_frame(
        &self,
        params: BrowserFrameAckParams,
    ) -> Result<BrowserFrameAckResponse, RpcError> {
        self.0.ack_browser_frame(params)
    }

    async fn unwatch_browser(
        &self,
        params: BrowserUnwatchParams,
    ) -> Result<BrowserUnwatchResponse, RpcError> {
        Ok(self.0.unwatch_browser(params))
    }
}

impl SettingsService for Watching {}

/// A client of `sessions` over an in-memory connection.
pub(super) async fn connect(sessions: &Arc<Sessions>) -> (Client, Notifications) {
    let (stream, served) = tokio::io::duplex(1 << 20);
    let info = DaemonInfo {
        version: "test".into(),
        pid: 0,
        build: BuildId::of_this_crate(),
    };
    let service = Arc::new(Watching(Arc::clone(sessions)));
    tokio::spawn(async move {
        rho_protocol::serve_connection(served, &info, service, std::future::pending()).await
    });
    let hello = ClientHello::command(ClientInfo {
        name: "browser-watch-test".into(),
        version: "0".into(),
    });
    let (client, notifications, _) = Client::handshake(stream, hello).await.unwrap();
    (client, notifications)
}

/// Opens a blank tab in `browser`'s context at the size its tabs render at,
/// and lists it in the session's view as tab `id`, as the session's browser
/// tools do.
pub(super) async fn open_tab(browser: &SessionBrowser, id: &str) -> Tab {
    let context = browser.context().await.unwrap();
    let tab = Tab::open(context.connection(), context.id(), browser.viewport())
        .await
        .unwrap();
    browser.show(|view| {
        view.tabs.push(ViewTab {
            id: id.into(),
            target: tab.page().target_id().clone(),
            title: String::new(),
            url: String::new(),
            loading: false,
        });
    });
    tab
}

/// The next of `notifications` that `pick` takes, if one comes within
/// `wait`.
pub(super) async fn next<T>(
    notifications: &mut Notifications,
    wait: Duration,
    pick: impl Fn(DaemonNotification) -> Option<T>,
) -> Option<T> {
    tokio::time::timeout(wait, async {
        loop {
            match notifications.recv().await {
                Some(notification) => {
                    if let Some(picked) = pick(notification) {
                        return picked;
                    }
                }
                None => panic!("the connection closed"),
            }
        }
    })
    .await
    .ok()
}

/// A person's tabs whose page has a pointer cursor everywhere, which carry
/// out nothing else.
pub(super) struct Pointing;

impl PersonTabs for Pointing {
    fn input(
        &self,
        _: String,
        _: BrowserInput,
        _: u64,
    ) -> BoxFuture<'_, Result<Option<BrowserCursor>, Refused>> {
        Box::pin(async { Ok(Some(BrowserCursor::Pointer)) })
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

    fn fit(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn follow(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}
