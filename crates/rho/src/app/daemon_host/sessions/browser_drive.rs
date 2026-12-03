//! A person driving a loaded session's browser from a client:
//! `rho/browser/control`, `input`, `navigate`, `tab`, `viewport` and
//! `close`. While a person drives it, the session's browser tools wait,
//! and its tabs render at the size the person's client reports; the
//! browser goes back to the agent, and its tabs to the agent's size, when
//! the person hands it back or their connection leaves.

use rho_browser::tab::Viewport;
use rho_protocol::{
    BrowserCloseParams, BrowserCloseResponse, BrowserControlDriver, BrowserControlParams,
    BrowserControlResponse, BrowserInputParams, BrowserInputResponse, BrowserNavigateParams,
    BrowserNavigateResponse, BrowserTabParams, BrowserTabResponse, BrowserViewport,
    BrowserViewportParams, BrowserViewportResponse, ConnectionId, ErrorCode, RpcError,
    SessionId as WireSessionId,
};

use super::Sessions;
use crate::browser::{drive::Refused, view::Driver, wire_viewport, SessionBrowser, VIEWPORT};

impl Sessions {
    /// Hands the session's browser to the person at `connection`, or back
    /// to the agent.
    pub(in crate::app::daemon_host) async fn control_browser(
        &self,
        connection: ConnectionId,
        params: BrowserControlParams,
    ) -> Result<BrowserControlResponse, RpcError> {
        let browser = self.session_browser(&params.session).await?;
        let viewport = match (params.driver, params.viewport) {
            (BrowserControlDriver::Agent, Some(_)) => {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "a hand-back names no viewport: the agent's tabs render at its own",
                ))
            }
            (BrowserControlDriver::Agent, None) => {
                browser.control(Driver::Agent, connection);
                VIEWPORT
            }
            (BrowserControlDriver::User, asked) => browser
                .take_over(connection, asked.map(person_viewport))
                .await
                .map_err(|refused| answer(&params.session, refused))?,
            _ => {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "an unknown browser driver",
                ))
            }
        };
        Ok(BrowserControlResponse::new(wire_viewport(viewport)))
    }

    /// Renders the session's tabs at the viewport the person driving views
    /// them at, clamped, answering the one applied.
    pub(in crate::app::daemon_host) async fn browser_viewport(
        &self,
        params: BrowserViewportParams,
    ) -> Result<BrowserViewportResponse, RpcError> {
        let browser = self.session_browser(&params.session).await?;
        let viewport = person_viewport(params.viewport);
        browser
            .person_resize(viewport)
            .map_err(|refused| answer(&params.session, refused))?;
        Ok(BrowserViewportResponse::new(wire_viewport(viewport)))
    }

    /// Hands back every browser the person at `connection` drives, as
    /// their client left.
    pub(in crate::app::daemon_host) fn browser_connection_left(&self, connection: ConnectionId) {
        let browsers: Vec<SessionBrowser> = self
            .loaded()
            .values()
            .filter_map(|session| session.browser.clone())
            .collect();
        for browser in browsers {
            browser.connection_left(connection);
        }
    }

    pub(in crate::app::daemon_host) async fn browser_input(
        &self,
        params: BrowserInputParams,
    ) -> Result<BrowserInputResponse, RpcError> {
        let browser = self.session_browser(&params.session).await?;
        browser
            .person_input(params.tab, params.input)
            .await
            .map_err(|refused| answer(&params.session, refused))?;
        Ok(BrowserInputResponse::default())
    }

    pub(in crate::app::daemon_host) async fn navigate_browser(
        &self,
        params: BrowserNavigateParams,
    ) -> Result<BrowserNavigateResponse, RpcError> {
        let browser = self.session_browser(&params.session).await?;
        browser
            .person_navigate(params.tab, params.to)
            .await
            .map_err(|refused| answer(&params.session, refused))?;
        Ok(BrowserNavigateResponse::default())
    }

    pub(in crate::app::daemon_host) async fn browser_tab(
        &self,
        params: BrowserTabParams,
    ) -> Result<BrowserTabResponse, RpcError> {
        let browser = self.session_browser(&params.session).await?;
        let opened = browser
            .person_tab(params.action)
            .await
            .map_err(|refused| answer(&params.session, refused))?;
        Ok(BrowserTabResponse::new(opened))
    }

    /// Closes the session's tabs and their browser context, whoever drives.
    pub(in crate::app::daemon_host) async fn close_browser(
        &self,
        params: BrowserCloseParams,
    ) -> Result<BrowserCloseResponse, RpcError> {
        let browser = self.session_browser(&params.session).await?;
        browser
            .close_tabs()
            .await
            .map_err(|refused| answer(&params.session, refused))?;
        Ok(BrowserCloseResponse::default())
    }

    /// The browser of loaded session `session`.
    async fn session_browser(&self, session: &WireSessionId) -> Result<SessionBrowser, RpcError> {
        self.loaded_session(session)
            .await?
            .and_then(|loaded| loaded.browser.clone())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("session {session} is not loaded with a browser"),
                )
            })
    }
}

/// The viewport a person's tabs render at for the one their client asked
/// for: clamped to the protocol's bounds, which the answer shows.
fn person_viewport(asked: BrowserViewport) -> Viewport {
    let clamped = BrowserViewportParams::clamp(asked);
    Viewport {
        width: clamped.width,
        height: clamped.height,
    }
}

/// What an action on `session`'s browser that was refused answers.
fn answer(session: &WireSessionId, refused: Refused) -> RpcError {
    match refused {
        Refused::NotDriver => RpcError::new(
            ErrorCode::NotDriver,
            format!(
                "the agent drives session {session}'s browser: take it over with rho/browser/control first"
            ),
        ),
        Refused::NoTools => RpcError::new(
            ErrorCode::InvalidParams,
            format!("session {session}'s browser tools are not running"),
        ),
        Refused::NoTab(tab) => RpcError::new(ErrorCode::InvalidParams, format!("no tab {tab}")),
        Refused::Invalid(reason) => RpcError::new(ErrorCode::InvalidParams, reason),
        Refused::Browser(error) => RpcError::new(ErrorCode::InternalError, error),
    }
}

#[cfg(test)]
#[path = "browser_drive_tests.rs"]
mod tests;
