//! The `Network` domain: what a target requests, and what comes back.

use super::{Command, Empty, EventKind};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// `Network.enable`: send the events below for every request from now on.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Enable {
    /// How many bytes of response bodies the browser keeps for
    /// [`GetResponseBody`], in all and for one response.
    pub max_total_buffer_size: u64,
    pub max_resource_buffer_size: u64,
}

impl Command for Enable {
    const METHOD: &'static str = "Network.enable";
    type Response = Empty;
}

/// `Network.disable`: stop, and let go of every body.
#[derive(Debug, Clone, Serialize)]
pub struct Disable {}

impl Command for Disable {
    const METHOD: &'static str = "Network.disable";
    type Response = Empty;
}

/// `Network.getResponseBody`: refused once the browser has let go of the
/// body, as when its page navigated.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetResponseBody {
    pub request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseBody {
    pub body: String,
    pub base64_encoded: bool,
}

impl Command for GetResponseBody {
    const METHOD: &'static str = "Network.getResponseBody";
    type Response = ResponseBody;
}

/// `Network.getRequestPostData`: a request's body.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetRequestPostData {
    pub request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostData {
    pub post_data: String,
    #[serde(default)]
    pub base64_encoded: bool,
}

impl Command for GetRequestPostData {
    const METHOD: &'static str = "Network.getRequestPostData";
    type Response = PostData;
}

/// Header names and values, as the protocol's object of strings.
pub type Headers = Map<String, Value>;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub url: String,
    pub method: String,
    #[serde(default)]
    pub headers: Headers,
    #[serde(default)]
    pub has_post_data: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Response {
    #[serde(default)]
    pub url: String,
    pub status: u16,
    #[serde(default)]
    pub status_text: String,
    #[serde(default)]
    pub headers: Headers,
    #[serde(default)]
    pub mime_type: String,
}

/// `Network.requestWillBeSent`. A redirect sends it again with the same id,
/// and the response that redirected.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestWillBeSent {
    pub request_id: String,
    #[serde(default)]
    pub loader_id: String,
    pub request: Request,
    /// Seconds on the browser's monotonic clock.
    pub timestamp: f64,
    /// Seconds since the Unix epoch.
    pub wall_time: f64,
    #[serde(default)]
    pub redirect_response: Option<Response>,
    /// Whether the extra-info events of the redirecting hop were, or will
    /// be, sent.
    #[serde(default)]
    pub redirect_has_extra_info: bool,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
}

impl EventKind for RequestWillBeSent {
    const METHOD: &'static str = "Network.requestWillBeSent";
}

/// `Network.requestWillBeSentExtraInfo`: the headers really sent, cookies
/// too. It may come before its [`RequestWillBeSent`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestWillBeSentExtraInfo {
    pub request_id: String,
    #[serde(default)]
    pub headers: Headers,
}

impl EventKind for RequestWillBeSentExtraInfo {
    const METHOD: &'static str = "Network.requestWillBeSentExtraInfo";
}

/// `Network.responseReceived`: a response's status and headers.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseReceived {
    pub request_id: String,
    pub response: Response,
    /// Whether the extra-info events were, or will be, sent.
    #[serde(default)]
    pub has_extra_info: bool,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
}

impl EventKind for ResponseReceived {
    const METHOD: &'static str = "Network.responseReceived";
}

/// `Network.responseReceivedExtraInfo`: the headers really received,
/// `Set-Cookie` too. It may come before its [`ResponseReceived`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseReceivedExtraInfo {
    pub request_id: String,
    #[serde(default)]
    pub headers: Headers,
}

impl EventKind for ResponseReceivedExtraInfo {
    const METHOD: &'static str = "Network.responseReceivedExtraInfo";
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadingFinished {
    pub request_id: String,
    pub timestamp: f64,
    /// Bytes received, headers too, as compressed on the wire.
    pub encoded_data_length: f64,
}

impl EventKind for LoadingFinished {
    const METHOD: &'static str = "Network.loadingFinished";
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadingFailed {
    pub request_id: String,
    pub timestamp: f64,
    /// Such as `net::ERR_CONNECTION_REFUSED`.
    pub error_text: String,
    #[serde(default)]
    pub blocked_reason: Option<String>,
    #[serde(default)]
    pub cors_error_status: Option<CorsErrorStatus>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorsErrorStatus {
    pub cors_error: String,
}

impl EventKind for LoadingFailed {
    const METHOD: &'static str = "Network.loadingFailed";
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSocketCreated {
    pub request_id: String,
    pub url: String,
}

impl EventKind for WebSocketCreated {
    const METHOD: &'static str = "Network.webSocketCreated";
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSocketWillSendHandshakeRequest {
    pub request_id: String,
    pub timestamp: f64,
    pub wall_time: f64,
    pub request: WebSocketRequest,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WebSocketRequest {
    #[serde(default)]
    pub headers: Headers,
}

impl EventKind for WebSocketWillSendHandshakeRequest {
    const METHOD: &'static str = "Network.webSocketWillSendHandshakeRequest";
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSocketHandshakeResponseReceived {
    pub request_id: String,
    pub response: Response,
}

impl EventKind for WebSocketHandshakeResponseReceived {
    const METHOD: &'static str = "Network.webSocketHandshakeResponseReceived";
}

/// The params of `Network.webSocketFrameSent` and
/// `Network.webSocketFrameReceived`, which are alike.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSocketFrameEvent {
    pub request_id: String,
    pub response: WebSocketFrame,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSocketFrame {
    /// 1 is text; any other frame's payload is base64.
    pub opcode: f64,
    pub payload_data: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(transparent)]
pub struct WebSocketFrameSent(pub WebSocketFrameEvent);

impl EventKind for WebSocketFrameSent {
    const METHOD: &'static str = "Network.webSocketFrameSent";
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(transparent)]
pub struct WebSocketFrameReceived(pub WebSocketFrameEvent);

impl EventKind for WebSocketFrameReceived {
    const METHOD: &'static str = "Network.webSocketFrameReceived";
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSocketFrameError {
    pub request_id: String,
    pub error_message: String,
}

impl EventKind for WebSocketFrameError {
    const METHOD: &'static str = "Network.webSocketFrameError";
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSocketClosed {
    pub request_id: String,
    pub timestamp: f64,
}

impl EventKind for WebSocketClosed {
    const METHOD: &'static str = "Network.webSocketClosed";
}
