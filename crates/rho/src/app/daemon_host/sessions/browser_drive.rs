//! A person taking a loaded session's browser over from a client with
//! `rho/browser/control`. While a person drives it, the session's browser
//! tools wait; the browser goes back to the agent when the person hands it
//! back or their connection leaves.

use rho_protocol::{
    BrowserControlDriver, BrowserControlParams, BrowserControlResponse, ConnectionId, ErrorCode,
    RpcError, SessionId as WireSessionId,
};

use super::Sessions;
use crate::browser::{view::Driver, SessionBrowser};

impl Sessions {
    /// Hands the session's browser to the person at `connection`, or back
    /// to the agent.
    pub(in crate::app::daemon_host) async fn control_browser(
        &self,
        connection: ConnectionId,
        params: BrowserControlParams,
    ) -> Result<BrowserControlResponse, RpcError> {
        let browser = self.session_browser(&params.session).await?;
        let driver = match params.driver {
            BrowserControlDriver::Agent => Driver::Agent,
            BrowserControlDriver::User => Driver::Person,
            _ => {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "an unknown browser driver",
                ))
            }
        };
        browser.control(driver, connection);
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

#[cfg(test)]
#[path = "browser_drive_tests.rs"]
mod tests;
