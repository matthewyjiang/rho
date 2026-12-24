//! The `Browser` domain.

use super::{BrowserContextId, Command, Empty, EventKind, FrameId};
use serde::{Deserialize, Serialize};

/// `Browser.getVersion`: what the browser is. rho also uses it as the first
/// call, to know the browser is ready.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GetVersion {}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    /// The CDP version, such as `1.3`.
    pub protocol_version: String,
    /// The product and version, such as `HeadlessChrome/158.0.8127.88`.
    pub product: String,
    pub user_agent: String,
}

impl Command for GetVersion {
    const METHOD: &'static str = "Browser.getVersion";
    type Response = Version;
}

/// `Browser.setDownloadBehavior`, for one browser context.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetDownloadBehavior {
    #[serde(flatten)]
    pub behavior: DownloadBehavior,
    pub browser_context_id: BrowserContextId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "behavior",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DownloadBehavior {
    /// Cancels every download.
    Deny,
    /// Saves each download in `download_path` under its guid, as
    /// `<guid>.crdownload` until it is complete, whatever name the site
    /// gives it.
    AllowAndName {
        download_path: String,
        /// Sends [`DownloadWillBegin`] and [`DownloadProgress`]. Once any
        /// context asks for them, the browser sends those of every context.
        events_enabled: bool,
    },
}

impl Command for SetDownloadBehavior {
    const METHOD: &'static str = "Browser.setDownloadBehavior";
    type Response = Empty;
}

/// `Browser.cancelDownload`: cancels a download and deletes what it saved.
/// Fails for one that has ended.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelDownload {
    pub guid: String,
    pub browser_context_id: BrowserContextId,
}

impl Command for CancelDownload {
    const METHOD: &'static str = "Browser.cancelDownload";
    type Response = Empty;
}

/// `Browser.downloadWillBegin`: a download starts. It does not say in which
/// browser context.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadWillBegin {
    /// The frame that caused it.
    pub frame_id: FrameId,
    pub guid: String,
    pub url: String,
    /// The name the site gives it.
    pub suggested_filename: String,
}

impl EventKind for DownloadWillBegin {
    const METHOD: &'static str = "Browser.downloadWillBegin";
}

/// `Browser.downloadProgress`, twice a second while a download runs, and
/// once when it ends.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub guid: String,
    /// 0 when the site did not say.
    pub total_bytes: f64,
    pub received_bytes: f64,
    pub state: DownloadState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadState {
    InProgress,
    Completed,
    /// Cancelled, or failed: the browser does not say which.
    Canceled,
}

impl EventKind for DownloadProgress {
    const METHOD: &'static str = "Browser.downloadProgress";
}

/// `Browser.close`: closes the browser gracefully. The browser may close the
/// pipe before it answers.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Close {}

impl Command for Close {
    const METHOD: &'static str = "Browser.close";
    type Response = Empty;
}
