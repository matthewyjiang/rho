//! A person driving a loaded session's browser from a client:
//! `rho/browser/control`, `input`, `navigate`, `tab` and `close`. While a
//! person drives it, the session's browser tools wait; the browser goes
//! back to the agent when the person hands it back or their connection
//! leaves.

use rho_protocol::{
    BrowserCloseParams, BrowserCloseResponse, BrowserControlDriver, BrowserControlParams,
    BrowserControlResponse, BrowserInputParams, BrowserInputResponse, BrowserNavigateParams,
    BrowserNavigateResponse, BrowserTabParams, BrowserTabResponse, ConnectionId, ErrorCode,
    RpcError, SessionId as WireSessionId,
};

use super::Sessions;
use crate::browser::{drive::Refused, view::Driver, SessionBrowser};

impl Sessions {
    /// Hands the session's browser to the person at `connection`, or back
    /// to the agent.
    pub(in crate::app::daemon_host) async fn control_browser(
        &self,
        connection: ConnectionId,
        params: BrowserControlParams,
    ) -> Result<BrowserControlResponse, RpcError> {
        let browser = self.session_browser(&params.session).await?;
        match params.driver {
            BrowserControlDriver::Agent => browser.control(Driver::Agent, connection),
            BrowserControlDriver::User => browser
                .take_over(connection)
                .await
                .map_err(|refused| answer(&params.session, refused))?,
            _ => {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "an unknown browser driver",
                ))
            }
        }
        Ok(BrowserControlResponse::default())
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
