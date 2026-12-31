//! Clients watching a loaded session's tabs: `rho/browser/watch`,
//! `frame_ack` and `unwatch`, served by the daemon's browser service.

use rho_browser::screencast::Fit;
use rho_protocol::{
    BrowserFrameAckParams, BrowserFrameAckResponse, BrowserFrames, BrowserUnwatchParams,
    BrowserUnwatchResponse, BrowserWatchParams, BrowserWatchResponse, ErrorCode, RpcError,
};

use super::Sessions;
use rho_sessions::browser::WatchRefused;

impl Sessions {
    /// Starts watching the session's tab. A session that is not loaded, or
    /// whose browser tools never ran, has no tabs.
    pub(in crate::app::daemon_host) async fn watch_browser(
        &self,
        params: BrowserWatchParams,
    ) -> Result<(BrowserWatchResponse, BrowserFrames), RpcError> {
        if params.max_width == 0 || params.max_height == 0 {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "a watch's frames need room: max_width {} by max_height {}",
                    params.max_width, params.max_height
                ),
            ));
        }
        let session = self.loaded_session(&params.session).await?;
        let no_tab = || {
            RpcError::new(
                ErrorCode::InvalidParams,
                format!("session {} has no tab {}", params.session, params.tab),
            )
        };
        let browser = session
            .and_then(|session| session.browser.clone())
            .ok_or_else(no_tab)?;
        let fit = Fit {
            max_width: params.max_width,
            max_height: params.max_height,
        };
        browser
            .watch(&params.tab, fit)
            .await
            .map_err(|refused| match refused {
                WatchRefused::NoTab => no_tab(),
                WatchRefused::Browser(error) => RpcError::new(
                    ErrorCode::InternalError,
                    format!("could not watch tab {}: {error}", params.tab),
                ),
            })
    }

    /// Lets a watch send its next frame.
    pub(in crate::app::daemon_host) fn ack_browser_frame(
        &self,
        params: BrowserFrameAckParams,
    ) -> Result<BrowserFrameAckResponse, RpcError> {
        let known = self
            .browsers
            .as_ref()
            .is_some_and(|browsers| browsers.ack_frame(&params.watch, params.seq));
        match known {
            true => Ok(BrowserFrameAckResponse::default()),
            false => Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!("no browser watch {} runs", params.watch),
            )),
        }
    }

    /// Ends a watch; one that already ended is fine.
    pub(in crate::app::daemon_host) fn unwatch_browser(
        &self,
        params: BrowserUnwatchParams,
    ) -> BrowserUnwatchResponse {
        if let Some(browsers) = &self.browsers {
            browsers.unwatch(&params.watch);
        }
        BrowserUnwatchResponse::default()
    }
}

#[cfg(test)]
#[path = "browser_watch_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "browser_watch_live_tests.rs"]
mod live_tests;

#[cfg(all(test, unix))]
#[path = "browser_watch_stream_tests.rs"]
mod stream_tests;

#[cfg(test)]
#[path = "browser_watch_test_client.rs"]
mod test_client;
