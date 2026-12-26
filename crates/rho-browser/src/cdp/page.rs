//! The `Page` domain.

use super::runtime::ExecutionContextId;
use super::{Command, Empty, EventKind, FrameId};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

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
    /// Whether it became a download, which leaves the tab on its page.
    #[serde(default)]
    pub is_download: bool,
}

impl Command for Navigate {
    const METHOD: &'static str = "Page.navigate";
    type Response = Navigated;
}

/// `Page.captureScreenshot` of the viewport, or of the `clip` region.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CaptureScreenshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<ImageFormat>,
    /// JPEG and WebP quality, 0 to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<Clip>,
}

/// A region to capture, in CSS pixels from the document's top left, not
/// the viewport's: add the scroll offsets from [`GetLayoutMetrics`] to a
/// viewport position. Only what is inside the viewport renders.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Clip {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Renders the region this many times larger.
    pub scale: f64,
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

/// `Page.setLifecycleEventsEnabled`: send [`LifecycleEvent`]s.
#[derive(Debug, Clone, Serialize)]
pub struct SetLifecycleEventsEnabled {
    pub enabled: bool,
}

impl Command for SetLifecycleEventsEnabled {
    const METHOD: &'static str = "Page.setLifecycleEventsEnabled";
    type Response = Empty;
}

/// `Page.lifecycleEvent`: a step in loading a frame's document, such as
/// `init` as a new document starts, `load`, or `networkAlmostIdle` once no
/// more than two requests have been open for 500 ms.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleEvent {
    pub frame_id: FrameId,
    /// The document's loader, as in [`Navigated::loader_id`].
    pub loader_id: String,
    pub name: String,
}

impl EventKind for LifecycleEvent {
    const METHOD: &'static str = "Page.lifecycleEvent";
}

/// `Page.frameStartedLoading`: the frame began a navigation, to a new
/// document or within its own. It comes within milliseconds of the click,
/// key or script that set it off, before the server answers.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameStartedLoading {
    pub frame_id: FrameId,
}

impl EventKind for FrameStartedLoading {
    const METHOD: &'static str = "Page.frameStartedLoading";
}

/// `Page.frameStoppedLoading`: the frame's navigation ended, whether or not
/// it brought a new document: one that became a download brings none.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameStoppedLoading {
    pub frame_id: FrameId,
}

impl EventKind for FrameStoppedLoading {
    const METHOD: &'static str = "Page.frameStoppedLoading";
}

/// `Page.frameStartedNavigating`: the frame began a navigation, before its
/// request is sent or checked.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameStartedNavigating {
    pub frame_id: FrameId,
    pub url: String,
    /// The loader of the document it is to bring.
    pub loader_id: String,
    /// Such as `differentDocument`, `reload` or `sameDocument`.
    pub navigation_type: String,
}

impl FrameStartedNavigating {
    pub(crate) fn is_within_document(&self) -> bool {
        matches!(
            self.navigation_type.as_str(),
            "sameDocument" | "historySameDocument"
        )
    }
}

impl EventKind for FrameStartedNavigating {
    const METHOD: &'static str = "Page.frameStartedNavigating";
}

/// `Page.frameScheduledNavigation`: the frame is to navigate in `delay`
/// seconds, as a page that refreshes says, or at once, as a script or a link
/// has it. For a `<meta>` refresh it comes just after the `load` event.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameScheduledNavigation {
    pub frame_id: FrameId,
    pub delay: f64,
    pub url: String,
}

impl EventKind for FrameScheduledNavigation {
    const METHOD: &'static str = "Page.frameScheduledNavigation";
}

/// `Page.frameClearedScheduledNavigation`: a [`FrameScheduledNavigation`]
/// began, or will not.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameClearedScheduledNavigation {
    pub frame_id: FrameId,
}

impl EventKind for FrameClearedScheduledNavigation {
    const METHOD: &'static str = "Page.frameClearedScheduledNavigation";
}

/// `Page.navigatedWithinDocument`: the frame moved within its document,
/// such as to an anchor or through the History API, loading nothing.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavigatedWithinDocument {
    pub frame_id: FrameId,
    pub url: String,
}

impl EventKind for NavigatedWithinDocument {
    const METHOD: &'static str = "Page.navigatedWithinDocument";
}

/// `Page.getNavigationHistory`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GetNavigationHistory {}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavigationHistory {
    /// The index of the current entry in `entries`.
    pub current_index: usize,
    pub entries: Vec<NavigationEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct NavigationEntry {
    pub id: i64,
    pub url: String,
}

impl Command for GetNavigationHistory {
    const METHOD: &'static str = "Page.getNavigationHistory";
    type Response = NavigationHistory;
}

/// `Page.navigateToHistoryEntry`: goes to an entry of
/// [`NavigationHistory`], as the back and forward buttons do.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NavigateToHistoryEntry {
    pub entry_id: i64,
}

impl Command for NavigateToHistoryEntry {
    const METHOD: &'static str = "Page.navigateToHistoryEntry";
    type Response = Empty;
}

/// `Page.reload`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Reload {}

impl Command for Reload {
    const METHOD: &'static str = "Page.reload";
    type Response = Empty;
}

/// `Page.javascriptDialogOpening`: the page opened `alert`, `confirm`,
/// `prompt` or a leave-page prompt. Until it is answered with
/// [`HandleJavaScriptDialog`], the page answers no other command.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct JavascriptDialogOpening {
    pub message: String,
    #[serde(rename = "type")]
    pub kind: DialogKind,
}

impl EventKind for JavascriptDialogOpening {
    const METHOD: &'static str = "Page.javascriptDialogOpening";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DialogKind {
    Alert,
    Confirm,
    Prompt,
    Beforeunload,
}

/// `Page.handleJavaScriptDialog`: answers the open dialog.
#[derive(Debug, Clone, Serialize)]
pub struct HandleJavaScriptDialog {
    pub accept: bool,
}

impl Command for HandleJavaScriptDialog {
    const METHOD: &'static str = "Page.handleJavaScriptDialog";
    type Response = Empty;
}

/// `Page.stopLoading`: stops the navigation under way, if any. Until it
/// commits, a navigation holds up the page's other commands, such as
/// `Page.getFrameTree` and `Runtime.evaluate`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StopLoading {}

impl Command for StopLoading {
    const METHOD: &'static str = "Page.stopLoading";
    type Response = Empty;
}

/// `Page.getFrameTree`: the page's frames, main frame first.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GetFrameTree {}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameTreeResult {
    pub frame_tree: FrameTree,
}

/// The browser's tree of frames as a list: the outermost first, and each frame
/// after the one it is in.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameTree(pub Vec<Frame>);

impl<'de> Deserialize<'de> for FrameTree {
    /// Reads one level at a time, since a page may nest its frames deeper than
    /// `serde_json` reads JSON.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Level {
            frame: Frame,
            #[serde(default)]
            child_frames: Vec<Box<RawValue>>,
        }
        let mut frames = Vec::new();
        let mut next = vec![Level::deserialize(deserializer)?];
        while let Some(level) = next.pop() {
            frames.push(level.frame);
            for child in level.child_frames.iter().rev() {
                next.push(serde_json::from_str(child.get()).map_err(D::Error::custom)?);
            }
        }
        Ok(Self(frames))
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub id: FrameId,
    /// The loader of the frame's current document. A new document has a
    /// new one; a move within the document keeps it.
    pub loader_id: String,
    pub url: String,
    /// The frame it is in; `None` for a tab's main frame.
    #[serde(default)]
    pub parent_id: Option<FrameId>,
    /// The address that did not load, when the frame shows an error page for
    /// it.
    #[serde(default)]
    pub unreachable_url: Option<String>,
}

/// `Page.frameNavigated`: a frame shows a new document. It comes before
/// what the document logs or requests.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FrameNavigated {
    pub frame: Frame,
}

impl EventKind for FrameNavigated {
    const METHOD: &'static str = "Page.frameNavigated";
}

/// `Page.addScriptToEvaluateOnNewDocument`: runs a script in each new
/// document of the target and its frames, before the document's own.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddScriptToEvaluateOnNewDocument {
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AddedScript {
    pub identifier: String,
}

impl Command for AddScriptToEvaluateOnNewDocument {
    const METHOD: &'static str = "Page.addScriptToEvaluateOnNewDocument";
    type Response = AddedScript;
}

impl Command for GetFrameTree {
    const METHOD: &'static str = "Page.getFrameTree";
    type Response = FrameTreeResult;
}

/// `Page.createIsolatedWorld`: a JavaScript world of its own over the
/// frame's DOM, so what the page's scripts changed in theirs, such as a
/// replaced built-in, does not reach code run there.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateIsolatedWorld {
    pub frame_id: FrameId,
    pub world_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IsolatedWorld {
    pub execution_context_id: ExecutionContextId,
}

impl Command for CreateIsolatedWorld {
    const METHOD: &'static str = "Page.createIsolatedWorld";
    type Response = IsolatedWorld;
}

/// `Page.getLayoutMetrics`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GetLayoutMetrics {}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutMetrics {
    pub css_visual_viewport: VisualViewport,
}

/// What the viewport shows, in CSS pixels.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualViewport {
    /// How far the document is scrolled.
    pub page_x: f64,
    pub page_y: f64,
    /// Its size, less any scrollbars.
    pub client_width: f64,
    pub client_height: f64,
}

impl Command for GetLayoutMetrics {
    const METHOD: &'static str = "Page.getLayoutMetrics";
    type Response = LayoutMetrics;
}

/// `Page.startScreencast`: send the page's frames as
/// [`ScreencastFrame`] events while it draws, scaled down to fit
/// `max_width` by `max_height`, never up. A page that does not change
/// sends one frame. The browser sends no more while three frames wait for
/// a [`ScreencastFrameAck`]; each ack is a credit for one more frame.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartScreencast {
    pub format: ImageFormat,
    /// JPEG quality, 0 to 100.
    pub quality: u8,
    pub max_width: u32,
    pub max_height: u32,
    /// Whether the browser keeps the newest frame it draws while out of
    /// credit, unencoded, and sends it on the next ack. Otherwise it drops
    /// what it draws meanwhile, as an older browser always does: this was
    /// added to the DevTools protocol in August 2026.
    pub send_last_frame: bool,
}

impl Command for StartScreencast {
    const METHOD: &'static str = "Page.startScreencast";
    type Response = Empty;
}

/// A frame of a screencast.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreencastFrame {
    /// The image, base64-encoded.
    pub data: String,
    pub metadata: ScreencastFrameMetadata,
    /// What [`ScreencastFrameAck`] names to ack the frame: the screencast's
    /// id, the same for each of its frames.
    pub session_id: i64,
}

impl EventKind for ScreencastFrame {
    const METHOD: &'static str = "Page.screencastFrame";
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreencastFrameMetadata {
    /// The viewport the frame shows, in CSS pixels: the size the tab
    /// rendered at when it drew the frame, which lags a resize by a frame
    /// or so.
    pub device_width: Option<f64>,
    pub device_height: Option<f64>,
    /// When the frame was drawn, in seconds since the Unix epoch.
    pub timestamp: Option<f64>,
    /// The same in seconds on a clock that never steps back. Older browsers
    /// leave it out.
    pub monotonic_timestamp: Option<f64>,
}

/// `Page.screencastFrameAck`: lets the browser send one more frame.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreencastFrameAck {
    pub session_id: i64,
}

impl Command for ScreencastFrameAck {
    const METHOD: &'static str = "Page.screencastFrameAck";
    type Response = Empty;
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
