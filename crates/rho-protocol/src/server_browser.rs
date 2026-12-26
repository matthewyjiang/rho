//! Decoding and running the `rho/browser/*` calls that answer once, for
//! [`crate::Service`]. Kept apart from [`crate::server_calls`] so the
//! browser's methods sit behind one [`crate::server_calls::ServiceCall`]
//! variant. `rho/browser/watch`, which keeps sending, is a stream request
//! ([`crate::server_streams`]).

use serde_json::Value;

use crate::methods::*;
use crate::{
    server::Service,
    server_codec::{decode_params, encode_result, Encoded},
    ConnectionId, ErrorCode, RpcError,
};

/// A `rho/browser/*` request, other than a watch, whose params decoded.
pub(crate) enum BrowserCall {
    FrameAck(BrowserFrameAckParams),
    Unwatch(BrowserUnwatchParams),
    Input(BrowserInputParams),
    Navigate(BrowserNavigateParams),
    Tab(BrowserTabParams),
    Control(BrowserControlParams),
    Viewport(BrowserViewportParams),
    Close(BrowserCloseParams),
}

impl BrowserCall {
    /// What every browser method's name starts with.
    pub(crate) const PREFIX: &str = "rho/browser/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one the protocol does not define.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            BROWSER_FRAME_ACK => decode_params::<BrowserFrameAck>(params).map(Self::FrameAck),
            BROWSER_UNWATCH => decode_params::<BrowserUnwatch>(params).map(Self::Unwatch),
            BROWSER_INPUT => decode_params::<BrowserInputMethod>(params).map(Self::Input),
            BROWSER_NAVIGATE => decode_params::<BrowserNavigate>(params).map(Self::Navigate),
            BROWSER_TAB => decode_params::<BrowserTabMethod>(params).map(Self::Tab),
            BROWSER_CONTROL => decode_params::<BrowserControl>(params).map(Self::Control),
            BROWSER_VIEWPORT => decode_params::<BrowserViewportMethod>(params).map(Self::Viewport),
            BROWSER_CLOSE => decode_params::<BrowserClose>(params).map(Self::Close),
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// Whether the call drives the browser for a person. A connection runs
    /// these one at a time, in the order it sent them, so a client may
    /// pipeline input: a key's release never lands before its press.
    pub(crate) fn drives(&self) -> bool {
        match self {
            Self::Input(_)
            | Self::Navigate(_)
            | Self::Tab(_)
            | Self::Control(_)
            | Self::Viewport(_)
            | Self::Close(_) => true,
            Self::FrameAck(_) | Self::Unwatch(_) => false,
        }
    }

    /// The session the call acts on, whose events published before its
    /// answer precede it, as a driver change before the answer that made
    /// it. A watch's ack and end name only the watch.
    pub(crate) fn session(&self) -> Option<&SessionId> {
        match self {
            Self::Input(BrowserInputParams { session, .. })
            | Self::Navigate(BrowserNavigateParams { session, .. })
            | Self::Tab(BrowserTabParams { session, .. })
            | Self::Control(BrowserControlParams { session, .. })
            | Self::Viewport(BrowserViewportParams { session, .. })
            | Self::Close(BrowserCloseParams { session }) => Some(session),
            Self::FrameAck(_) | Self::Unwatch(_) => None,
        }
    }

    /// Runs the call, which connection `from` sent, returning its answer.
    pub(crate) async fn run<Svc: Service>(
        self,
        service: &Svc,
        from: ConnectionId,
    ) -> Result<Encoded, RpcError> {
        match self {
            Self::FrameAck(params) => {
                encode_result::<BrowserFrameAck>(&service.ack_browser_frame(params).await?)
            }
            Self::Unwatch(params) => {
                encode_result::<BrowserUnwatch>(&service.unwatch_browser(params).await?)
            }
            Self::Input(params) => {
                encode_result::<BrowserInputMethod>(&service.browser_input(params).await?)
            }
            Self::Navigate(params) => {
                encode_result::<BrowserNavigate>(&service.navigate_browser(params).await?)
            }
            Self::Tab(params) => {
                encode_result::<BrowserTabMethod>(&service.browser_tab(params).await?)
            }
            Self::Control(params) => {
                encode_result::<BrowserControl>(&service.control_browser_from(from, params).await?)
            }
            Self::Viewport(params) => {
                encode_result::<BrowserViewportMethod>(&service.browser_viewport(params).await?)
            }
            Self::Close(params) => {
                encode_result::<BrowserClose>(&service.close_browser(params).await?)
            }
        }
    }
}
