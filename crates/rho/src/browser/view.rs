//! What a session's browser looks like to its clients: whether it runs, its
//! tabs, and which one is current. The session's browser tools keep it up
//! to date through the session's [`super::SessionBrowser`], and the daemon
//! reports each change to the session's clients as
//! [`rho_protocol::SessionEvent::Browser`].
//!
//! A browser call names the tab it acted on with a [`ToolAsset`] the
//! session's events turn into [`rho_protocol::ToolContent::Browser`], as
//! the `ui` tool names the surface it showed.

use rho_sdk::tool::{ToolAsset, ToolMetadata};

/// A session's browser.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BrowserView {
    pub(crate) state: BrowserState,
    /// The session's tabs, in the order they opened.
    pub(crate) tabs: Vec<ViewTab>,
    /// The tab the agent's calls use when they name none.
    pub(crate) current: Option<String>,
    pub(crate) driver: Driver,
}

/// Who drives a session's browser.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(feature = "browser"), allow(dead_code))]
pub(crate) enum Driver {
    /// The agent's browser tools.
    #[default]
    Agent,
    /// A person, from a client; the agent's browser tools wait.
    Person,
}

/// Where a session's browser stands. Only a build with the browser starts
/// one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(feature = "browser"), allow(dead_code))]
pub(crate) enum BrowserState {
    /// No browser call came yet.
    #[default]
    NotStarted,
    /// A call is starting the browser, or downloading it first.
    Starting,
    Running,
    /// The browser closed after going unused, or as its config changed.
    Unloaded,
    /// The browser exited on its own.
    Crashed,
}

/// One of a session's tabs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ViewTab {
    pub(crate) id: String,
    /// The browser's own id for the tab, which a watch screencasts.
    #[cfg(feature = "browser")]
    pub(crate) target: rho_browser::cdp::TargetId,
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) loading: bool,
}

/// The media type of the [`ToolAsset`] that names the tab a browser call
/// acted on: the tab's id, as UTF-8.
const TAB_MEDIA_TYPE: &str = "application/vnd.rho.browser-tab";

/// `metadata` naming `tab` as the one the call acted on.
#[cfg_attr(not(feature = "browser"), allow(dead_code))]
pub(crate) fn acted_on(metadata: ToolMetadata, tab: &str) -> ToolMetadata {
    metadata.asset(ToolAsset::new(TAB_MEDIA_TYPE, tab.as_bytes().to_vec()))
}

/// The tab `metadata` names, if a browser call acted on one.
pub(crate) fn shown_tab(metadata: &ToolMetadata) -> Option<rho_protocol::ToolContent> {
    metadata
        .assets()
        .iter()
        .find(|asset| asset.media_type() == TAB_MEDIA_TYPE)
        .and_then(|asset| String::from_utf8(asset.bytes().to_vec()).ok())
        .map(|tab| rho_protocol::ToolContent::Browser { tab })
}
