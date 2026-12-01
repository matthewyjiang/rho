//! The `Fetch` domain: pausing requests so the client decides whether each
//! one goes ahead.

use super::{Command, Empty, EventKind, FrameId};
use serde::{Deserialize, Serialize};

/// `Fetch.enable`: pause the requests that match `patterns` until the
/// client answers each [`RequestPaused`].
#[derive(Debug, Clone, Serialize)]
pub struct Enable {
    pub patterns: Vec<RequestPattern>,
}

impl Command for Enable {
    const METHOD: &'static str = "Fetch.enable";
    type Response = Empty;
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPattern {
    /// Such as `*` for every URL.
    pub url_pattern: String,
    pub resource_type: ResourceType,
    pub request_stage: RequestStage,
}

/// What a request loads. Only the kinds rho pauses are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResourceType {
    /// A page or a frame's page, including each redirect on the way.
    Document,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RequestStage {
    /// Before the request is sent.
    Request,
}

/// Identifies a paused request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RequestId(pub String);

/// `Fetch.requestPaused`: a request waits for [`ContinueRequest`] or
/// [`FailRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPaused {
    pub request_id: RequestId,
    pub request: PausedRequest,
    pub frame_id: FrameId,
    pub resource_type: ResourceType,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PausedRequest {
    pub url: String,
}

impl EventKind for RequestPaused {
    const METHOD: &'static str = "Fetch.requestPaused";
}

/// `Fetch.continueRequest`: lets a paused request go ahead unchanged.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinueRequest {
    pub request_id: RequestId,
}

impl Command for ContinueRequest {
    const METHOD: &'static str = "Fetch.continueRequest";
    type Response = Empty;
}

/// `Fetch.failRequest`: fails a paused request. A page or frame refused
/// this way shows Chrome's error page for `net::ERR_BLOCKED_BY_CLIENT`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailRequest {
    pub request_id: RequestId,
    pub error_reason: ErrorReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ErrorReason {
    BlockedByClient,
}

impl Command for FailRequest {
    const METHOD: &'static str = "Fetch.failRequest";
    type Response = Empty;
}
