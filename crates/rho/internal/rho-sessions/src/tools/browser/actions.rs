//! The tools that act on a page: the clicks, `hover`, `type`, `key` and
//! `form_input`, and when config turns them on, `javascript_exec` and
//! `file_upload`.
//!
//! Each finds the frame that gets its input and asks the policy about it
//! ([`recipient`](super::recipient)), sends the input, then waits for the page
//! and that frame to act on it: two drawn frames, or, when the input starts a
//! navigation of the tab, until the page it leads to is ready (see
//! [`Watch::settle`]).

use super::crashed::frame_gone;
use super::documents::with_parent;
use super::keys::Chord;
use super::loading;
use super::opt_in::{self, Uploads};
use super::recipient::Asks;
use super::schema::{FIND_LIMIT, NAVIGATION_LIMIT};
use super::tabs::{answer, execution, frame_answer, on_node, Node, OpenTab};
use super::text;
use super::typing::{press_keys, type_text};
use crate::browser::view::Placed;
use crate::browser::VIEWPORT;
use rho_browser::cdp::dom::Quad;
use rho_browser::cdp::input::{DispatchMouseEvent, Modifiers, MouseButton, MouseEventKind};
use rho_browser::frames::{Argument, Frame, Hit};
use rho_browser::tab::{Effect, LoadError, Viewport, Watch};
use rho_browser::CdpError;
use rho_protocol::{BrowserRect, BrowserViewport};
use rho_sdk::tool::ToolError;
use serde::Deserialize;
use serde_json::{json, Value};

/// An action on a page.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Act {
    /// A click or hover over `target`, holding `modifiers`.
    Point {
        pointer: Pointer,
        target: Target,
        modifiers: Modifiers,
    },
    /// Typing text at the page's focus.
    Type(String),
    /// Pressing `chords` in turn, `repeat` times over. `text` is the keys
    /// as the model wrote them, for the reply.
    Key {
        text: String,
        chords: Vec<Chord>,
        repeat: u8,
    },
    /// Setting the form field a ref names to a string, number or boolean.
    FormInput { element: String, value: Value },
    /// Running the model's JavaScript in the page (`javascript_exec`).
    Script(String),
    /// Setting the files of the file input a ref names (`file_upload`).
    Upload { element: String, files: Uploads },
}

/// Where a pointer action lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    /// The element a ref such as `ref_3` names, at the center of its box.
    Ref(String),
    /// A point in the viewport, in CSS pixels.
    Point { x: u32, y: u32 },
}

/// What a pointer action does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pointer {
    Left,
    Right,
    Middle,
    Double,
    Triple,
    Hover,
}

impl Pointer {
    /// The button it clicks and how many times, or `None` for a hover.
    fn clicks(self) -> Option<(MouseButton, u32)> {
        match self {
            Self::Left => Some((MouseButton::Left, 1)),
            Self::Right => Some((MouseButton::Right, 1)),
            Self::Middle => Some((MouseButton::Middle, 1)),
            Self::Double => Some((MouseButton::Left, 2)),
            Self::Triple => Some((MouseButton::Left, 3)),
            Self::Hover => None,
        }
    }

    /// What it did to `what`, for the reply.
    fn done(self, what: &str) -> String {
        match self {
            Self::Left => format!("Clicked {what}."),
            Self::Right => format!("Right-clicked {what}."),
            Self::Middle => format!("Middle-clicked {what}."),
            Self::Double => format!("Double-clicked {what}."),
            Self::Triple => format!("Triple-clicked {what}."),
            Self::Hover => format!("Hovered over {what}."),
        }
    }
}

/// What an action did, for the reply, and where the element it acted on
/// by ref was just before it acted, for a client to outline.
#[derive(Debug)]
pub(super) struct Done {
    pub(super) text: String,
    pub(super) placed: Option<Placed>,
    /// Whether it set off a navigation that led to no page, as one that
    /// becomes a download does.
    pub(super) may_download: bool,
}

/// Does `act` on `open`'s page, which the policy allowed, and says what it
/// did. `asks` is for a frame from another site that gets it.
pub(super) async fn run(open: &mut OpenTab, act: &Act, asks: &Asks<'_>) -> Result<Done, ToolError> {
    match act {
        Act::Point {
            pointer,
            target,
            modifiers,
        } => point(open, *pointer, target, *modifiers, asks).await,
        Act::Type(text) => type_text(open, text, asks).await,
        Act::Key {
            text,
            chords,
            repeat,
        } => press_keys(open, text, chords, *repeat, asks).await,
        Act::FormInput { element, value } => form_input(open, element, value, asks).await,
        Act::Script(script) => {
            let page = open.page().await?;
            let url = open.url().await;
            asks.still_on(&url)?;
            open.acted_in.clear();
            let watch = open.watch();
            let value = opt_in::run_script(open, script, &page, &url).await?;
            settle(open, watch, value, /*frame*/ None).await
        }
        Act::Upload { element, files } => {
            let node = allowed_node(open, element, asks).await?;
            let watch = open.watch();
            let done = opt_in::upload(&node, files).await?;
            settle(open, watch, done, Some(node.frame())).await
        }
    }
}

/// What the node `hit` is: `null` when it is `this` or inside it. Without
/// `hit`, what `this` is. A text node or pseudo-element stands for its
/// element, and a label for the control it clicks. Runs after [`PARENT`].
const COVER: &str = r##"function (hit) {
  const element = (node) => node.nodeType === undefined ? node.element
    : node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement;
  const at = element(hit ?? this);
  if (at === null) return { tag: null, id: "", classes: "" };
  if (hit) {
    const self = element(this);
    if (self === null) return null;
    // A label passes no click on from a link, a control or another label in it.
    const controls = "a[href], audio[controls], button, details, embed, iframe, input, label, select, textarea, video[controls]";
    let passes = true;
    for (let up = at; up; up = parent(up)) {
      if (up === self || (passes && up instanceof HTMLLabelElement && up.control === self)) return null;
      passes &&= !Element.prototype.matches.call(up, controls);
    }
  }
  const classes = typeof at.className === "string" ? at.className.trim() : "";
  return { tag: at.localName, id: at.id, classes };
}"##;

/// What covers the point an element would be clicked at.
#[derive(Deserialize)]
struct Cover {
    /// The covering element's tag, or none when no element is there.
    tag: Option<String>,
    id: String,
    classes: String,
}

impl Cover {
    /// A short description, such as `<div id="banner">`.
    fn describe(&self) -> String {
        let Some(tag) = &self.tag else {
            return "no element".to_owned();
        };
        let mut text = format!("<{tag}");
        for (name, value) in [("id", &self.id), ("class", &self.classes)] {
            if !value.is_empty() {
                text.push_str(&format!(" {name}={}", text::quoted(value)));
            }
        }
        text.push('>');
        text
    }
}

/// Sets a form field to `value`, firing the events typing would, and
/// returns `{set}` with what it shows now, or `{refused}` with why not,
/// leaving the field as it was. A select's options are listed up to
/// `limit`; one that takes several adds the option to those selected.
const SET_VALUE: &str = r##"function (value, limit) {
  const el = this;
  if (el.nodeType !== Node.ELEMENT_NODE) return { refused: "not_field", tag: "#text" };
  const tag = el.localName;
  const fire = () => {
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };
  if (el.matches(":disabled")) return { refused: "disabled" };
  if (tag === "select") {
    const wanted = String(value);
    const options = [...el.options];
    const option = options.find(o => o.value === wanted)
      ?? options.find(o => o.textContent.trim() === wanted.trim());
    if (option === undefined) {
      return { refused: "no_option", options: options.slice(0, limit).map(o => o.textContent.trim()) };
    }
    if (option.disabled) return { refused: "option_disabled" };
    if (el.multiple) option.selected = true;
    else for (const other of options) other.selected = other === option;
    fire();
    return { set: option.textContent.trim() };
  }
  if (tag === "input" && (el.type === "checkbox" || el.type === "radio")) {
    if (typeof value !== "boolean") return { refused: "needs_boolean", type: el.type };
    if (el.type === "radio" && el.checked && !value) return { refused: "radio_off" };
    if (el.checked !== value) el.click();
    if (el.checked !== value) return { refused: "unchanged" };
    return { set: value };
  }
  if (tag === "input" && ["file", "button", "submit", "reset", "image"].includes(el.type)) {
    return { refused: "not_field", tag: "input type=" + el.type };
  }
  if (tag === "input" || tag === "textarea") {
    if (el.readOnly) return { refused: "readonly" };
    const text = String(value);
    const before = el.value;
    el.focus();
    el.value = text;
    if (el.value !== text) {
      const shows = el.value;
      el.value = before;
      return { refused: "rejected", type: el.type, shows };
    }
    fire();
    return { set: el.value };
  }
  return { refused: el.isContentEditable ? "editable" : "not_field", tag };
}"##;

/// What [`SET_VALUE`] returns.
#[derive(Deserialize)]
#[serde(untagged)]
enum SetValue {
    Set { set: Value },
    Refused(Refusal),
}

/// Why [`SET_VALUE`] did not set a field.
#[derive(Deserialize)]
#[serde(tag = "refused", rename_all = "snake_case")]
enum Refusal {
    Disabled,
    Readonly,
    /// A radio button asked to turn off.
    RadioOff,
    /// A checkbox or radio button the page kept as it was.
    Unchanged,
    /// A select with no such option, and its first options.
    NoOption {
        options: Vec<String>,
    },
    OptionDisabled,
    /// A checkbox or radio button given a value that is not a boolean.
    NeedsBoolean {
        #[serde(rename = "type")]
        kind: String,
    },
    /// A field that did not take the value, and what it showed with it.
    Rejected {
        #[serde(rename = "type")]
        kind: String,
        shows: String,
    },
    /// An editable element that is not a form field.
    Editable {
        tag: String,
    },
    NotField {
        tag: String,
    },
}

impl Refusal {
    fn message(&self, element: &str) -> String {
        match self {
            Self::Disabled => format!("{element} is disabled, so it cannot be set."),
            Self::Readonly => format!("{element} is read-only, so it cannot be set."),
            Self::NoOption { options } => format!(
                "{element} has no option with that value or text. Its options: {}.",
                options
                    .iter()
                    .map(|option| text::quoted(option))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::OptionDisabled => {
                format!("{element}'s option with that value or text is disabled.")
            }
            Self::NeedsBoolean { kind } => {
                format!("{element} is a {kind}; set it with true or false.")
            }
            Self::RadioOff => format!(
                "{element} is a radio button, which is turned off by setting another in its group."
            ),
            Self::Unchanged => format!("{element} did not change: the page kept it as it was."),
            Self::Rejected { kind, shows } => format!(
                "{element} is a {kind} field and did not take that value: it showed {} with it, so it was left as it was.",
                text::quoted(shows)
            ),
            Self::Editable { tag } => format!(
                "{element} is an editable <{tag}>, not a form field: click it and type instead."
            ),
            Self::NotField { tag } => format!(
                "{element} is a <{tag}>, not a form field form_input can set: use a text field, text area, checkbox, radio button or select."
            ),
        }
    }
}

/// Clicks or hovers over `target`, holding `modifiers`.
async fn point(
    open: &mut OpenTab,
    pointer: Pointer,
    target: &Target,
    modifiers: Modifiers,
    asks: &Asks<'_>,
) -> Result<Done, ToolError> {
    let ((mut x, mut y), mut placed) = aim(open, target).await?;
    let allowed = asks.recipient_at(open, x, y).await?;
    if allowed.is_foreign() {
        allowed.ask(asks).await?;
        // A person may have taken long to answer, and a hover is an action too.
        ((x, y), placed) = aim(open, target).await?;
        asks.recipient_at(open, x, y).await?.still(&allowed)?;
    }
    let mut frame = allowed.frame.clone();
    let watch = open.watch();
    let mouse = |kind, button, click_count| DispatchMouseEvent {
        kind,
        x,
        y,
        button,
        click_count,
        modifiers,
        delta_x: None,
        delta_y: None,
    };
    open.call(&mouse(
        MouseEventKind::Moved,
        /*button*/ None,
        /*click_count*/ None,
    ))
    .await?;
    match pointer.clicks() {
        None => open.acted_in.hovers(&allowed),
        Some((button, count)) => {
            for click in 1..=count {
                // A page can put a frame under the pointer when it moves or
                // clicks.
                let now = asks.recipient_at(open, x, y).await;
                let now = now
                    .and_then(|now| now.still(&allowed).map(|()| now))
                    .map_err(|error| match click {
                        1 => error,
                        _ => ToolError::new(
                            error.kind(),
                            format!(
                                "Clicked {} of {count} times, then stopped. {}",
                                click - 1,
                                error.message()
                            ),
                        ),
                    })?;
                open.acted_in.acts(&now);
                frame = now.frame;
                for kind in [MouseEventKind::Pressed, MouseEventKind::Released] {
                    open.call(&mouse(kind, Some(button), Some(click))).await?;
                }
            }
        }
    }
    let what = match target {
        Target::Ref(element) => format!("element {element}"),
        Target::Point { x, y } => format!("({x}, {y})"),
    };
    let done = settle(open, watch, pointer.done(&what), Some(&frame)).await?;
    Ok(Done { placed, ..done })
}

/// The point `target` names, and for an element, where it is.
async fn aim(open: &OpenTab, target: &Target) -> Result<((f64, f64), Option<Placed>), ToolError> {
    match target {
        Target::Point { x, y } => Ok(((f64::from(*x), f64::from(*y)), None)),
        Target::Ref(element) => {
            let drawn = element_box(open, element).await?;
            let placed = Placed {
                element: element.clone(),
                rect: drawn.rect(),
                viewport: BrowserViewport::new(VIEWPORT.width, VIEWPORT.height),
            };
            Ok((drawn.center(), Some(placed)))
        }
    }
}

/// The node `element` names, once the policy allowed acting in its frame,
/// where the agent then acts.
async fn allowed_node<'a>(
    open: &mut OpenTab,
    element: &'a str,
    asks: &Asks<'_>,
) -> Result<Node<'a>, ToolError> {
    // Ahead of the ref, which a page that moved made stale.
    asks.still_on(&open.url().await)?;
    let mut node = open.node(element).await?;
    let recipient = asks.recipient_of(&node).await?;
    if recipient.is_foreign() {
        recipient.ask(asks).await?;
        // A person may have taken long to answer.
        node = open.node(element).await?;
    }
    open.acted_in.acts(&recipient);
    Ok(node)
}

/// Sets the form field `element` names to `value`.
async fn form_input(
    open: &mut OpenTab,
    element: &str,
    value: &Value,
    asks: &Asks<'_>,
) -> Result<Done, ToolError> {
    let node = allowed_node(open, element, asks).await?;
    let watch = open.watch();
    let arguments = [value.clone(), json!(FIND_LIMIT)].map(Argument::Value);
    let answer = node.call(SET_VALUE, arguments.into()).await?;
    let answer: SetValue = serde_json::from_value(answer)
        .map_err(|error| execution(format!("the browser answered oddly: {error}")))?;
    let shown = match answer {
        SetValue::Set { set } => set,
        SetValue::Refused(refusal) => return Err(execution(refusal.message(element))),
    };
    let shown = match shown {
        Value::String(shown) => text::quoted(&shown),
        other => other.to_string(),
    };
    settle(
        open,
        watch,
        format!("Set {element} to {shown}."),
        Some(node.frame()),
    )
    .await
}

/// The part of `element`'s box in the viewport, once scrolled into view,
/// whose center a click lands on, if nothing covers it there.
async fn element_box(open: &OpenTab, element: &str) -> Result<Visible, ToolError> {
    let node = open.node(element).await?;
    open.scroll_into_view(&node).await?;
    let drawn = uncovered_box(open, &node).await;
    if drawn.is_err() && is_zoomed(&node).await {
        return Err(execution(format!(
            "{element} is in a frame that the page zooms, where rho cannot tell its place, so it stopped. The element is scrolled into view: take a screenshot and use its coordinates."
        )));
    }
    drawn
}

/// Whether the browser gives wrong boxes for `node`: it leaves out the CSS
/// `zoom` of a frame's element when both documents are in one process.
async fn is_zoomed(node: &Node<'_>) -> bool {
    const ZOOM: &str = r##"function () {
  return Object.getOwnPropertyDescriptor(Element.prototype, "currentCSSZoom").get.call(this);
}"##;
    let zoomed = async {
        for pair in node.path.frames().windows(2) {
            let [around, inside] = pair else {
                unreachable!("windows of two")
            };
            if around.session().session_id() == inside.session().session_id() {
                let owner = around.owner_of(&inside.document.frame).await?;
                let zoom = around.call_on(owner, ZOOM, Vec::new()).await?;
                if zoom.as_f64().is_some_and(|zoom| zoom != 1.0) {
                    return Ok(true);
                }
            }
        }
        Ok::<_, CdpError>(false)
    };
    answer(zoomed).await.unwrap_or(false)
}

/// `node`'s box in the viewport, if nothing covers its center.
async fn uncovered_box(open: &OpenTab, node: &Node<'_>) -> Result<Visible, ToolError> {
    let element = node.name;
    let drawn = drawn_box(node).await?;
    let (x, y) = drawn.center();
    let hit = frame_answer(open.tab().node_at(x, y), |error| {
        execution(format!(
            "rho could not tell what a click on {element} would hit, so it stopped: {error}. Take a screenshot to see the page, then try again."
        ))
    })
    .await?;
    match cover(node, &hit).await? {
        None => Ok(drawn),
        Some(cover) => Err(execution(format!(
            "{element} is covered by {} at ({x:.0}, {y:.0}), which would get the click instead. Close or move what covers it, or click by coordinate.",
            cover.describe()
        ))),
    }
}

/// What `hit` is, unless it is `node` or inside it. Asked from the tab down,
/// since a frame cannot tell what the page lays over it.
async fn cover(node: &Node<'_>, hit: &Hit) -> Result<Option<Cover>, ToolError> {
    let script = with_parent(COVER);
    let frames = hit.path.frames();
    let own = frames
        .iter()
        .position(|frame| frame.document == node.frame().document);
    let cover = match own {
        // In the node's document, or in a frame there.
        Some(own) => {
            let at = match frames.get(own + 1) {
                Some(inside) => on_node(node.frame().owner_of(&inside.document.frame))
                    .await?
                    .ok_or_else(|| node.stale())?,
                None => hit.node,
            };
            node.call(&script, vec![Argument::Node(at)]).await?
        }
        None => on_node(hit.path.frame().call_on(hit.node, &script, vec![]))
            .await?
            .ok_or_else(|| node.stale())?,
    };
    serde_json::from_value(cover)
        .map_err(|error| execution(format!("the browser answered oddly: {error}")))
}

/// The part of `node`'s box in the viewport, and in the frames it is in.
async fn drawn_box(node: &Node<'_>) -> Result<Visible, ToolError> {
    // A node the page does not draw has no box.
    let drawn = on_node(node.path.drawn(node.id)).await?;
    let visible = drawn.and_then(|drawn| visible_box(&drawn.quads, &drawn.frames, VIEWPORT));
    visible.ok_or_else(|| {
        execution(format!(
            "{} is not visible in the viewport, so it cannot be clicked: it may be hidden or have no size. Use read_page or screenshot to find what to click.",
            node.name
        ))
    })
}

/// The part within the viewport of an element's box, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Visible {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Visible {
    /// The smallest upright box around `quad`.
    fn bounds(quad: &Quad) -> Self {
        let [x0, y0, x1, y1, x2, y2, x3, y3] = *quad;
        Self {
            left: x0.min(x1).min(x2).min(x3),
            top: y0.min(y1).min(y2).min(y3),
            right: x0.max(x1).max(x2).max(x3),
            bottom: y0.max(y1).max(y2).max(y3),
        }
    }

    /// What both cover, which may be nothing.
    fn common(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    /// Its center, where a click lands.
    fn center(self) -> (f64, f64) {
        (
            (self.left + self.right) / 2.0,
            (self.top + self.bottom) / 2.0,
        )
    }

    /// It rounded out to whole pixels. It lies within the viewport, so
    /// each edge fits a `u32`.
    fn rect(self) -> BrowserRect {
        let (left, top) = (self.left.floor(), self.top.floor());
        BrowserRect::new(
            left as u32,
            top as u32,
            (self.right.ceil() - left) as u32,
            (self.bottom.ceil() - top) as u32,
        )
    }
}

/// The part of the first of `quads` within `viewport` and all of `frames`, as
/// far as their bounds go, that is at least a pixel each way, so its center is
/// on the element.
fn visible_box(quads: &[Quad], frames: &[Quad], viewport: Viewport) -> Option<Visible> {
    let shown = Visible {
        left: 0.0,
        top: 0.0,
        right: f64::from(viewport.width),
        bottom: f64::from(viewport.height),
    };
    let shown = frames
        .iter()
        .fold(shown, |shown, frame| shown.common(Visible::bounds(frame)));
    quads
        .iter()
        .map(|quad| shown.common(Visible::bounds(quad)))
        .find(|it| it.right - it.left >= 1.0 && it.bottom - it.top >= 1.0)
}

/// Waits for the input sent since `watch` began to take effect in the page
/// and in `frame`, the one that got it if known, then says `done`, with a note
/// when the page it led to did not load, or still does.
pub(super) async fn settle(
    open: &mut OpenTab,
    watch: Watch,
    done: String,
    frame: Option<&Frame>,
) -> Result<Done, ToolError> {
    let drawn = async {
        // A page that cannot run the script has acted all the same.
        let _ = open.drawn(frame).await;
    };
    let settled = watch.settle(drawn, NAVIGATION_LIMIT).await;
    let unfinished = open.tab().take_unfinished();
    let (mut text, may_download) = match settled {
        Ok(Effect::Stayed) => (done, false),
        Ok(Effect::Navigated) => (
            match unfinished {
                Some(unfinished) => {
                    let left_open = loading::left_open("The page it led to", &unfinished).await;
                    format!("{done} {left_open}")
                }
                None => done,
            },
            false,
        ),
        Ok(Effect::Stopped) => (done, true),
        // The call's reply tells of it: see `crashed`.
        Err(LoadError::Crashed) => (done, false),
        Err(LoadError::TimedOut(limit)) => (format!(
            "{done} The page it led to was still loading after {} s, so its loading was stopped. Use screenshot or read_page to see what loaded.{}",
            limit.as_secs(),
            loading::was_missing(unfinished)
        ), false),
        Err(LoadError::NextFailed { from, to, reason }) => {
            let failed = loading::next_failed(&from, &to, reason.as_deref()).await;
            (format!("{done} {failed}"), false)
        }
        Err(LoadError::Closed) => {
            return Err(execution(format!(
                "{done} Then the tab closed, or the browser exited."
            )))
        }
        Err(
            error @ (LoadError::Cdp(_)
            | LoadError::Failed(_)
            | LoadError::Download
            | LoadError::NoHistory(_)),
        ) => {
            return Err(execution(format!(
                "{done} Then the browser could not tell what it did: {error}"
            )))
        }
    };
    // A page that died is told of with any call: see `crashed`.
    let apart = frame.filter(|frame| open.is_apart(frame));
    if let Some(crash) = apart.and_then(|frame| frame.session().crash()) {
        text.push_str(&format!(" {}", frame_gone(&crash)));
    }
    Ok(Done {
        text,
        placed: None,
        may_download,
    })
}

#[cfg(test)]
#[path = "actions_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "actions_live_tests.rs"]
pub(super) mod live_tests;
