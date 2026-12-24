//! A session's browser, which the daemon runs for the session's browser
//! tools: a client watches a tab as a stream of frames, and a person may
//! take the browser over from the agent, drive it, and hand it back.
//!
//! The session reports its browser with [`super::SessionEvent::Browser`]
//! and the tab a tool call acted on with [`super::ToolContent::Browser`],
//! and the element it acted on by ref with
//! [`super::ToolContent::BrowserElement`].
//! Frames do not travel in the session's event stream, which a client
//! replays: [`BROWSER_WATCH`] starts a stream of [`BROWSER_FRAME`]
//! notifications of its own, which the daemon paces by the client's
//! [`BROWSER_FRAME_ACK`]s, and [`BROWSER_CURSOR`] notifications while a
//! person drives.
//!
//! While a person drives, the session's tabs render at the size the client
//! they view them in reports ([`BROWSER_VIEWPORT`]); while the agent
//! drives, at the daemon's own size (1280 by 800 CSS pixels in rho's), so
//! its screenshots and coordinates stay the same from call to call. Each frame
//! carries the viewport it shows ([`BrowserFrameParams::viewport`]).
//!
//! A daemon built without a browser, or from before these methods, answers
//! each with [`crate::ErrorCode::MethodNotFound`]: the client shows no
//! browser.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{is_zero, SessionId};

/// Watch one of a session's tabs: the response names the watch and the
/// viewport frames are drawn at, then [`BROWSER_FRAME`] notifications
/// follow, each a frame of the tab as it draws. A tab that does not change
/// sends none. The daemon sends at most [`BrowserWatchParams::FRAMES_IN_FLIGHT`]
/// frames the client has not acked with [`BROWSER_FRAME_ACK`], so a slow
/// link gets fewer frames rather than a queue of old ones. The watch ends
/// with [`BROWSER_UNWATCH`], when the tab closes, or with the connection.
/// An unknown session is [`crate::ErrorCode::SessionNotFound`]; a tab the
/// session does not have is [`crate::ErrorCode::InvalidParams`].
pub const BROWSER_WATCH: &str = "rho/browser/watch";

/// A frame of a watched tab, which the client acks with
/// [`BROWSER_FRAME_ACK`] once it has drawn it. Never buffered or replayed:
/// a client that attaches late sees the next frame.
pub const BROWSER_FRAME: &str = "rho/browser/frame";

/// The pointer's cursor over a watched tab, while a person drives: the
/// page's CSS `cursor` under the pointer, which the client shows over the
/// frame. The daemon works it out from the page after the person's mouse
/// input, frame or not (a link without hover styles redraws nothing), so
/// it approximates a browser's own: see [`BrowserCursor`]. It
/// goes outside the frames' pacing, with no ack. The page has one pointer,
/// so every watch of the tab gets the cursor under whichever client's
/// pointer moved last. A client shows its default cursor before the first
/// and while the agent drives, ignoring one that arrives then: it was sent
/// before the hand-back. A daemon from before it never sends it.
pub const BROWSER_CURSOR: &str = "rho/browser/cursor";

/// Ack a frame of a watch, so the daemon sends the next. Acking a frame
/// acks those before it. An unknown watch is
/// [`crate::ErrorCode::InvalidParams`].
pub const BROWSER_FRAME_ACK: &str = "rho/browser/frame_ack";

/// End a watch. Ending one that already ended succeeds.
pub const BROWSER_UNWATCH: &str = "rho/browser/unwatch";

/// Send a person's input to one of a session's tabs: a mouse button, the
/// wheel, a key, or text an input method composed. Only while a person
/// drives the browser ([`BROWSER_CONTROL`]); while the agent does, it is
/// [`crate::ErrorCode::NotDriver`].
///
/// A connection runs its input, navigate, tab, control, viewport and close
/// requests one at a time, in the order it sent them, each once the one before has
/// answered. So a client may send input without waiting for answers, and a
/// key's release never lands before its press.
///
/// A mouse move and a wheel event are answered as soon as the daemon takes
/// them, before the page has them. A tab the session does not have is still
/// refused, but a failure after the answer goes unreported. While the
/// session's tabs are still taking earlier input, those that come are
/// merged: the newest move replaces the one waiting, and wheel events of
/// one scroll (in one tab, close together, with the same modifiers and
/// neither direction reversed) reach the page as one, with the sum of their
/// `dx` and `dy`. A move sent between two such wheel events may reach the
/// page after both. A wheel event that cannot join the one waiting goes
/// after it, and is answered once the page has it.
///
/// Any other input, a [`BROWSER_NAVIGATE`] and a [`BROWSER_TAB`] send what
/// still waits first. A hand-back, another take-over, a [`BROWSER_CLOSE`]
/// and the end of the connection that drives drop it, and a
/// [`BROWSER_VIEWPORT`] may resize the tab before it.
///
/// Requests from different connections have no order between them.
pub const BROWSER_INPUT: &str = "rho/browser/input";

/// Load a URL in one of a session's tabs, or go back, forward or reload,
/// as the browser's address bar and buttons do. The URL follows the
/// `navigate` tool's rules, so one the tool refuses is
/// [`crate::ErrorCode::InvalidParams`]. Only while a person drives the
/// browser, as [`BROWSER_INPUT`].
pub const BROWSER_NAVIGATE: &str = "rho/browser/navigate";

/// Open, close or switch to one of a session's tabs, as the browser's tab
/// strip does. Only while a person drives the browser, as
/// [`BROWSER_INPUT`].
pub const BROWSER_TAB: &str = "rho/browser/tab";

/// Take the session's browser over from the agent, or hand it back. While
/// a person drives it, the agent's browser tools wait; a call already
/// running finishes first. The browser goes back to the agent when the
/// connection that took it closes. The change shows in the next
/// [`super::SessionEvent::Browser`].
///
/// Taking over a browser that is not running, as one that never started,
/// unloaded or crashed, starts it as an agent's call would, and answers
/// once it runs. A person may take over the browser of any session rho's
/// own loop runs, whether or not its agent has the browser tools. A take-over
/// that cannot give the person a browser changes nothing: a session that is
/// closing is [`crate::ErrorCode::InvalidParams`], and a browser that
/// cannot start
/// [`crate::ErrorCode::InternalError`], saying why.
///
/// A take-over may name the size the person views the browser at
/// ([`BrowserControlParams::viewport`]), which the session's tabs then
/// render at, as with [`BROWSER_VIEWPORT`]; a browser the take-over starts
/// opens its tabs at it. Handing the browser back puts the tabs back at
/// the agent's size.
pub const BROWSER_CONTROL: &str = "rho/browser/control";

/// Set the viewport the session's tabs render at while a person drives:
/// the content area of the client they view the browser in, in whole CSS
/// pixels, rounded down so the page fits the view. Every tab the session
/// has takes it, and tabs opened while the person drives open at it. Each
/// side is clamped to 320 by 256 at least and 4096 by 4096 at most
/// ([`BrowserViewportParams::clamp`]); the
/// answer is the viewport applied, which frames show from then on
/// ([`BrowserFrameParams::viewport`]).
///
/// Any client attached to the session may set it while a person drives,
/// as with [`BROWSER_INPUT`], so the size follows the client the person
/// uses; the last one set wins. A client sets it when it takes the
/// browser over and when its view of the browser resizes, not
/// otherwise, so two open clients do not take turns resizing the tabs.
/// While the agent drives, it is [`crate::ErrorCode::NotDriver`]: the
/// agent's tabs keep the daemon's size.
pub const BROWSER_VIEWPORT: &str = "rho/browser/viewport";

/// Close the session's browser: its tabs and the browser context they live
/// in. The agent's next browser call opens a new one, and learns that the
/// session's earlier tabs are gone.
pub const BROWSER_CLOSE: &str = "rho/browser/close";

/// A session's browser, as [`super::SessionEvent::Browser`] reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionBrowser {
    pub state: BrowserState,
    /// The session's tabs, in the order they opened.
    pub tabs: Vec<BrowserTab>,
    /// The tab the agent's browser tools use when a call names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    pub driver: BrowserDriver,
}

impl SessionBrowser {
    /// Builds it from each of its fields.
    pub fn new(
        state: BrowserState,
        tabs: Vec<BrowserTab>,
        current: Option<String>,
        driver: BrowserDriver,
    ) -> Self {
        Self {
            state,
            tabs,
            current,
            driver,
        }
    }
}

/// Where a session's browser stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserState {
    /// No browser call came yet.
    NotStarted,
    /// The browser is starting, or downloading first.
    Starting,
    Running,
    /// The browser closed after going unused for a while; the next browser
    /// call starts it again, with none of the session's earlier tabs.
    Unloaded,
    /// The browser exited on its own; the next browser call starts it
    /// again, with none of the session's earlier tabs.
    Crashed,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// One of a session's tabs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserTab {
    /// The tab's id, such as `tab-2`, as the agent's browser tools name it.
    pub tab: String,
    /// The page's title, from the page, on one line and cut short.
    pub title: String,
    /// The page's URL, on one line and cut short.
    pub url: String,
    /// Whether the tab is loading a page.
    pub loading: bool,
}

impl BrowserTab {
    /// Builds it from each of its fields.
    pub fn new(
        tab: impl Into<String>,
        title: impl Into<String>,
        url: impl Into<String>,
        loading: bool,
    ) -> Self {
        Self {
            tab: tab.into(),
            title: title.into(),
            url: url.into(),
            loading,
        }
    }
}

/// Who drives a session's browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserDriver {
    /// The agent's browser tools; a person's input is refused.
    Agent,
    /// A person, through [`BROWSER_INPUT`]; the agent's browser tools wait.
    User,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// One watch of a tab, unique across the daemon's life and unguessable, so
/// only the client that started it can name it.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct BrowserWatchId(String);

impl BrowserWatchId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BrowserWatchId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Params of [`BROWSER_WATCH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserWatchParams {
    pub session: SessionId,
    pub tab: String,
    /// The largest frame, in pixels, the client draws: the daemon scales
    /// frames down to fit, keeping their shape.
    pub max_width: u32,
    pub max_height: u32,
}

impl BrowserWatchParams {
    /// How many frames the daemon sends a watch ahead of its acks. Two
    /// keep one frame drawing while the next travels; a client that acks
    /// late gets fewer frames, not older ones. Without acks, Chrome's
    /// screencast sent one frame and stopped (chrome-headless-shell 158).
    pub const FRAMES_IN_FLIGHT: usize = 2;

    /// Builds it from each of its fields.
    pub fn new(
        session: SessionId,
        tab: impl Into<String>,
        max_width: u32,
        max_height: u32,
    ) -> Self {
        Self {
            session,
            tab: tab.into(),
            max_width,
            max_height,
        }
    }
}

/// Result of [`BROWSER_WATCH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserWatchResponse {
    pub watch: BrowserWatchId,
    /// The tab's viewport in CSS pixels as the watch starts, which
    /// [`BROWSER_INPUT`]'s coordinates are in until a frame names another
    /// ([`BrowserFrameParams::viewport`]): a frame shows all of it, at its
    /// own size.
    pub viewport: BrowserViewport,
}

impl BrowserWatchResponse {
    /// Builds it from each of its fields.
    pub fn new(watch: BrowserWatchId, viewport: BrowserViewport) -> Self {
        Self { watch, viewport }
    }
}

/// A size in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserViewport {
    pub width: u32,
    pub height: u32,
}

impl BrowserViewport {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// The element a finished browser call acted on by ref, as
/// [`super::ToolContent::BrowserElement`] carries it: where it was in the
/// tab's viewport just before the call acted, for a client to outline it
/// over the tab's frames.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserElement {
    /// The tab, such as `tab-2`, which the call's
    /// [`super::ToolContent::Browser`] names too.
    pub tab: String,
    /// The ref the call named, such as `ref_12`.
    pub element: String,
    /// The part of the element's box inside the viewport, rounded out to
    /// whole CSS pixels.
    pub rect: BrowserRect,
    /// The viewport `rect` was measured in, which a watch's frames show
    /// whole when they show the same one ([`BrowserFrameParams::viewport`]).
    pub viewport: BrowserViewport,
}

impl BrowserElement {
    /// Builds it from each of its fields.
    pub fn new(
        tab: impl Into<String>,
        element: impl Into<String>,
        rect: BrowserRect,
        viewport: BrowserViewport,
    ) -> Self {
        Self {
            tab: tab.into(),
            element: element.into(),
            rect,
            viewport,
        }
    }
}

/// A rectangle in CSS pixels, from the viewport's top left corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl BrowserRect {
    pub fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Params of the [`BROWSER_FRAME`] notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserFrameParams {
    pub watch: BrowserWatchId,
    /// The frame's number in its watch, from 1, which its ack names.
    pub seq: u64,
    /// The image's type, such as `image/jpeg`.
    pub mime: String,
    /// The image, base64-encoded.
    pub data: String,
    /// The image's size in pixels, which shows the whole viewport.
    pub width: u32,
    pub height: u32,
    /// When the browser drew the frame, in Unix milliseconds.
    pub at: u64,
    /// The tab's viewport in CSS pixels as this frame shows it, which
    /// [`BROWSER_INPUT`]'s coordinates are in from this frame on: it
    /// changes as [`BROWSER_VIEWPORT`] resizes the tab, or when the agent
    /// gets it back. Absent from a daemon from before it, whose tabs keep
    /// the viewport [`BROWSER_WATCH`] answered with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<BrowserViewport>,
}

impl BrowserFrameParams {
    /// Builds it from each of its fields but `viewport`, which
    /// [`Self::with_viewport`] sets.
    pub fn new(
        watch: BrowserWatchId,
        seq: u64,
        mime: impl Into<String>,
        data: impl Into<String>,
        width: u32,
        height: u32,
        at: u64,
    ) -> Self {
        Self {
            watch,
            seq,
            mime: mime.into(),
            data: data.into(),
            width,
            height,
            at,
            viewport: None,
        }
    }

    /// The frame, showing `viewport`.
    pub fn with_viewport(self, viewport: BrowserViewport) -> Self {
        Self {
            viewport: Some(viewport),
            ..self
        }
    }
}

/// Params of the [`BROWSER_CURSOR`] notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserCursorParams {
    pub watch: BrowserWatchId,
    pub cursor: BrowserCursor,
}

impl BrowserCursorParams {
    pub fn new(watch: BrowserWatchId, cursor: BrowserCursor) -> Self {
        Self { watch, cursor }
    }
}

/// A CSS `cursor` keyword, as the page under the pointer computes it. The
/// daemon resolves `auto` as a browser does for the common cases, `text`
/// over text and editable fields and `default` elsewhere, and an image
/// cursor (`url(...)`) to the keyword it falls back to. Under an iframe,
/// it is the iframe's own `cursor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum BrowserCursor {
    Default,
    None,
    ContextMenu,
    Help,
    Pointer,
    Progress,
    Wait,
    Cell,
    Crosshair,
    Text,
    VerticalText,
    Alias,
    Copy,
    Move,
    NoDrop,
    NotAllowed,
    Grab,
    Grabbing,
    EResize,
    NResize,
    NeResize,
    NwResize,
    SResize,
    SeResize,
    SwResize,
    WResize,
    EwResize,
    NsResize,
    NeswResize,
    NwseResize,
    ColResize,
    RowResize,
    AllScroll,
    ZoomIn,
    ZoomOut,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it. Show the default cursor.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`BROWSER_FRAME_ACK`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserFrameAckParams {
    pub watch: BrowserWatchId,
    pub seq: u64,
}

impl BrowserFrameAckParams {
    pub fn new(watch: BrowserWatchId, seq: u64) -> Self {
        Self { watch, seq }
    }
}

/// Result of [`BROWSER_FRAME_ACK`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserFrameAckResponse {}

/// Params of [`BROWSER_UNWATCH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserUnwatchParams {
    pub watch: BrowserWatchId,
}

impl BrowserUnwatchParams {
    pub fn new(watch: BrowserWatchId) -> Self {
        Self { watch }
    }
}

/// Result of [`BROWSER_UNWATCH`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserUnwatchResponse {}

/// Params of [`BROWSER_INPUT`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserInputParams {
    pub session: SessionId,
    pub tab: String,
    pub input: BrowserInput,
}

impl BrowserInputParams {
    pub fn new(session: SessionId, tab: impl Into<String>, input: BrowserInput) -> Self {
        Self {
            session,
            tab: tab.into(),
            input,
        }
    }
}

/// A person's input to a tab. Coordinates are CSS pixels in the viewport
/// [`BROWSER_WATCH`] answered with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserInput {
    /// The pointer moved, or a button went down or up there.
    Mouse {
        action: BrowserMouseAction,
        x: f64,
        y: f64,
        /// The button that went down or up; none for a move.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        button: Option<BrowserMouseButton>,
        /// Which click of a run this is: 2 for the second of a double
        /// click. 0 for a move.
        #[serde(default, skip_serializing_if = "is_zero")]
        clicks: u32,
        #[serde(default, skip_serializing_if = "BrowserModifiers::is_none")]
        modifiers: BrowserModifiers,
    },
    /// The wheel turned with the pointer at `(x, y)`, scrolling by
    /// `(dx, dy)` CSS pixels.
    Wheel {
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
        #[serde(default, skip_serializing_if = "BrowserModifiers::is_none")]
        modifiers: BrowserModifiers,
    },
    /// A key went down or up.
    Key {
        action: BrowserKeyAction,
        /// `KeyboardEvent.key`, such as `a`, `Enter` or `ArrowUp`.
        key: String,
        /// `KeyboardEvent.code`, such as `KeyA`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        /// What the key types, for a key going down that types something.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "BrowserModifiers::is_none")]
        modifiers: BrowserModifiers,
    },
    /// Text an input method composed, inserted at the focus.
    Text { text: String },
}

/// What a mouse input did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserMouseAction {
    Moved,
    Pressed,
    Released,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserMouseButton {
    Left,
    Middle,
    Right,
}

/// Whether a key input went down or up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserKeyAction {
    Down,
    Up,
}

/// The modifier keys held during an input; a key not named is up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserModifiers {
    #[serde(default, skip_serializing_if = "is_false")]
    pub alt: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub ctrl: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub meta: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub shift: bool,
}

impl BrowserModifiers {
    /// None held.
    pub const NONE: Self = Self {
        alt: false,
        ctrl: false,
        meta: false,
        shift: false,
    };

    fn is_none(&self) -> bool {
        *self == Self::NONE
    }

    pub fn with_alt(self) -> Self {
        Self { alt: true, ..self }
    }

    pub fn with_ctrl(self) -> Self {
        Self { ctrl: true, ..self }
    }

    pub fn with_meta(self) -> Self {
        Self { meta: true, ..self }
    }

    pub fn with_shift(self) -> Self {
        Self {
            shift: true,
            ..self
        }
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

/// Result of [`BROWSER_INPUT`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserInputResponse {}

/// Params of [`BROWSER_NAVIGATE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserNavigateParams {
    pub session: SessionId,
    pub tab: String,
    pub to: BrowserDestination,
}

impl BrowserNavigateParams {
    pub fn new(session: SessionId, tab: impl Into<String>, to: BrowserDestination) -> Self {
        Self {
            session,
            tab: tab.into(),
            to,
        }
    }
}

/// Where [`BROWSER_NAVIGATE`] takes a tab.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserDestination {
    /// A URL as a person typed it: one without a scheme is `https`, or
    /// `http` for `localhost` and private network addresses.
    Url {
        url: String,
    },
    Back,
    Forward,
    Reload,
}

/// Result of [`BROWSER_NAVIGATE`]: answered once the page starts loading,
/// which the next [`super::SessionEvent::Browser`] shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserNavigateResponse {}

/// Params of [`BROWSER_TAB`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserTabParams {
    pub session: SessionId,
    pub action: BrowserTabAction,
}

impl BrowserTabParams {
    pub fn new(session: SessionId, action: BrowserTabAction) -> Self {
        Self { session, action }
    }
}

/// What [`BROWSER_TAB`] does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserTabAction {
    /// Open a blank tab and make it current, within the session's tab
    /// limit.
    New,
    Close {
        tab: String,
    },
    /// Make a tab current, as the agent's `switch_tab` does.
    Activate {
        tab: String,
    },
}

/// Result of [`BROWSER_TAB`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserTabResponse {
    /// The tab a [`BrowserTabAction::New`] opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<String>,
}

impl BrowserTabResponse {
    pub fn new(opened: Option<String>) -> Self {
        Self { opened }
    }
}

/// Params of [`BROWSER_CONTROL`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserControlParams {
    pub session: SessionId,
    pub driver: BrowserControlDriver,
    /// For [`BrowserControlDriver::User`], the size the person views the
    /// browser at, as [`BrowserViewportParams::viewport`]. Without it, the
    /// tabs keep the size they have. Handing the browser back with one is
    /// [`crate::ErrorCode::InvalidParams`]: the agent's tabs keep the
    /// daemon's size.
    ///
    /// NEXT_MAJOR(rho-protocol): carry the viewport on BrowserControlDriver::User so a hand-back cannot name one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<BrowserViewport>,
}

impl BrowserControlParams {
    pub fn new(session: SessionId, driver: BrowserControlDriver) -> Self {
        Self {
            session,
            driver,
            viewport: None,
        }
    }

    /// The take-over, for a person viewing the browser at `viewport`.
    pub fn with_viewport(self, viewport: BrowserViewport) -> Self {
        Self {
            viewport: Some(viewport),
            ..self
        }
    }
}

/// Who [`BROWSER_CONTROL`] hands the browser to: [`BrowserDriver`]'s
/// values, without its `unknown`, since a request names only a driver the
/// daemon knows. A value it does not know is
/// [`crate::ErrorCode::InvalidParams`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserControlDriver {
    /// Hand the browser back to the agent's browser tools.
    Agent,
    /// Take the browser over for the person.
    User,
}

/// Result of [`BROWSER_CONTROL`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserControlResponse {
    /// The viewport the session's tabs render at now: the take-over's
    /// [`BrowserControlParams::viewport`] as clamped, the size they kept
    /// without one, or the agent's once handed back. Absent from a daemon
    /// from before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<BrowserViewport>,
}

impl BrowserControlResponse {
    pub fn new(viewport: BrowserViewport) -> Self {
        Self {
            viewport: Some(viewport),
        }
    }
}

/// Params of [`BROWSER_VIEWPORT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserViewportParams {
    pub session: SessionId,
    /// The content area of the client the person views the browser in, in
    /// whole CSS pixels, rounded down so the page fits the view. Each side
    /// is clamped to 320 by 256 at least and 4096 by 4096 at most.
    pub viewport: BrowserViewport,
}

impl BrowserViewportParams {
    /// The smallest viewport a person's tabs render at: 320 by 256 CSS
    /// pixels, the size WCAG 2.1's reflow criterion (1.4.10) asks pages to
    /// work at. A smaller view shows the tab scaled down.
    pub const MIN: BrowserViewport = BrowserViewport {
        width: 320,
        height: 256,
    };

    /// The largest viewport a person's tabs render at: 4096 by 4096 CSS
    /// pixels, past a 4K (3840 by 2160) view. A tripwire for a client
    /// that sends a size in device pixels, or a runaway one: a 4096-square
    /// tab drew its first frame of a busy page in 190 ms, 2.1 MiB at
    /// JPEG q60, an 8192-square one in 500 ms, and a 16384-square one in
    /// 2.5 s (chrome-headless-shell 158, Linux).
    pub const MAX: BrowserViewport = BrowserViewport {
        width: 4096,
        height: 4096,
    };

    pub fn new(session: SessionId, viewport: BrowserViewport) -> Self {
        Self { session, viewport }
    }

    /// The viewport a person's tabs render at for `asked`: each side
    /// clamped to [`Self::MIN`] and [`Self::MAX`]. [`BROWSER_VIEWPORT`] and
    /// a take-over's [`BrowserControlParams::viewport`] both apply it.
    pub fn clamp(asked: BrowserViewport) -> BrowserViewport {
        BrowserViewport {
            width: asked.width.clamp(Self::MIN.width, Self::MAX.width),
            height: asked.height.clamp(Self::MIN.height, Self::MAX.height),
        }
    }
}

/// Result of [`BROWSER_VIEWPORT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserViewportResponse {
    /// The viewport applied: the one asked for, each side clamped to 320 by
    /// 256 at least and 4096 by 4096 at most ([`BrowserViewportParams::clamp`]).
    pub viewport: BrowserViewport,
}

impl BrowserViewportResponse {
    pub fn new(viewport: BrowserViewport) -> Self {
        Self { viewport }
    }
}

/// Params of [`BROWSER_CLOSE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserCloseParams {
    pub session: SessionId,
}

impl BrowserCloseParams {
    pub fn new(session: SessionId) -> Self {
        Self { session }
    }
}

/// Result of [`BROWSER_CLOSE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BrowserCloseResponse {}

#[cfg(test)]
#[path = "browser_tests.rs"]
mod tests;
