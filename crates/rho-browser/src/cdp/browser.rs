//! The `Browser` domain.

use super::{BrowserContextId, Command, Empty};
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
    pub behavior: DownloadBehavior,
    pub browser_context_id: BrowserContextId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadBehavior {
    /// Cancels every download.
    Deny,
}

impl Command for SetDownloadBehavior {
    const METHOD: &'static str = "Browser.setDownloadBehavior";
    type Response = Empty;
}

/// `Browser.close`: closes the browser gracefully. The browser may close the
/// pipe before it answers.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Close {}

impl Command for Close {
    const METHOD: &'static str = "Browser.close";
    type Response = Empty;
}
