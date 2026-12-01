//! The `Page` domain.

use super::{Command, Empty, EventKind, FrameId};
use serde::{Deserialize, Serialize};

/// `Page.enable`: start sending `Page.*` events for this target.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Enable {}

impl Command for Enable {
    const METHOD: &'static str = "Page.enable";
    type Response = Empty;
}

/// `Page.navigate`. The response arrives once the navigation commits or
/// fails, before the page loads. A navigation to a new document fires
/// [`LoadEventFired`] once it loads. One within the current document, such
/// as from `/page#one` to `/page#two`, is done when it answers: it has no
/// [`Navigated::loader_id`] and fires no load event, only
/// `Page.navigatedWithinDocument`.
#[derive(Debug, Clone, Serialize)]
pub struct Navigate {
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Navigated {
    pub frame_id: FrameId,
    /// The loader of the new document; `None` when the navigation stayed
    /// within the current one.
    pub loader_id: Option<String>,
    /// Why the navigation failed, such as `net::ERR_NAME_NOT_RESOLVED`. The
    /// call itself still succeeds, and the tab shows Chrome's error page.
    pub error_text: Option<String>,
}

impl Command for Navigate {
    const METHOD: &'static str = "Page.navigate";
    type Response = Navigated;
}

/// `Page.captureScreenshot` of the viewport.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CaptureScreenshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<ImageFormat>,
    /// JPEG and WebP quality, 0 to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Screenshot {
    /// The image, base64-encoded.
    pub data: String,
}

impl Command for CaptureScreenshot {
    const METHOD: &'static str = "Page.captureScreenshot";
    type Response = Screenshot;
}

/// `Page.loadEventFired`: the page's `load` event.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LoadEventFired {
    pub timestamp: f64,
}

impl EventKind for LoadEventFired {
    const METHOD: &'static str = "Page.loadEventFired";
}
