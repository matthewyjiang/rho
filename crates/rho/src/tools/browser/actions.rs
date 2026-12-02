//! The tools that act on a page: the clicks, `hover`, `type`, `key` and
//! `form_input`.
//!
//! Each sends its input, then waits for the page to act on it: two drawn
//! frames, or, when the input starts a navigation of the tab, until the
//! page it leads to is ready (see [`Watch::settle`]).

use super::keys::{self, Chord, Typed, MODIFIERS};
use super::schema::NAVIGATION_LIMIT;
use super::tabs::{execution, OpenTab, VIEWPORT};
use super::view::NEXT_FRAMES;
use rho_browser::cdp::dom::GetContentQuads;
use rho_browser::cdp::input::{
    DispatchKeyEvent, DispatchMouseEvent, InsertText, KeyEventKind, Modifiers, MouseButton,
    MouseEventKind,
};
use rho_browser::cdp::BackendNodeId;
use rho_browser::tab::{Effect, LoadError, Watch};
use rho_sdk::tool::ToolError;
use serde::Deserialize;
use serde_json::{json, Value};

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
    /// Presses and releases `button` `count` times: 2 for a double click.
    Click { button: MouseButton, count: u32 },
    /// Moves the pointer there.
    Hover,
}

/// Whether the element under `(x, y)` is `this` or inside it, or else a
/// short description of what is there instead. A text node stands for its
/// element, and a label for the control it clicks.
const UNCOVERED: &str = r##"function (x, y) {
  const self = this.nodeType === Node.ELEMENT_NODE ? this : this.parentElement;
  const root = this.getRootNode();
  const hit = (typeof root.elementFromPoint === "function" ? root : document).elementFromPoint(x, y);
  if (hit === null) return "nothing";
  if (self === null || self === hit || self.contains(hit)) return null;
  if (hit.closest("label")?.control === self) return null;
  let text = "<" + hit.localName;
  if (hit.id) text += ' id="' + hit.id.slice(0, 40) + '"';
  const classes = typeof hit.className === "string" ? hit.className.trim() : "";
  if (classes) text += ' class="' + classes.slice(0, 60) + '"';
  return text + ">";
}"##;

/// Sets a form field to `value`, firing the events typing would, and
/// returns `{set}` with what it shows now, or `{refused}` with why not.
const SET_VALUE: &str = r##"function (value) {
  const el = this;
  if (el.nodeType !== Node.ELEMENT_NODE) return { refused: "not_field", tag: "#text" };
  const tag = el.localName;
  const fire = () => {
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };
  if (el.disabled) return { refused: "disabled" };
  if (tag === "select") {
    const wanted = String(value);
    const options = [...el.options];
    const option = options.find(o => o.value === wanted)
      ?? options.find(o => o.textContent.trim() === wanted.trim());
    if (option === undefined) {
      return { refused: "no_option", options: options.slice(0, 20).map(o => o.textContent.trim()) };
    }
    for (const other of options) other.selected = other === option;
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
    el.focus();
    el.value = text;
    if (el.value !== text) return { refused: "rejected", type: el.type, shows: el.value };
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
struct Refusal {
    refused: String,
    /// The element's tag.
    #[serde(default)]
    tag: String,
    /// An input's type.
    #[serde(default, rename = "type")]
    kind: String,
    /// What a field that did not take the value shows.
    #[serde(default)]
    shows: String,
    /// A select's options, the first 20.
    #[serde(default)]
    options: Vec<String>,
}

impl Refusal {
    fn message(&self, element: &str) -> String {
        let Self {
            refused,
            tag,
            kind,
            shows,
            options,
        } = self;
        match refused.as_str() {
            "disabled" => format!("{element} is disabled, so it cannot be set."),
            "readonly" => format!("{element} is read-only, so it cannot be set."),
            "no_option" => format!(
                "{element} has no option with that value or text. Its options: {}.",
                options
                    .iter()
                    .map(|option| format!("\"{option}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            "needs_boolean" => format!("{element} is a {kind}; set it with true or false."),
            "radio_off" => format!(
                "{element} is a radio button, which is turned off by setting another in its group."
            ),
            "unchanged" => format!("{element} did not change: the page kept it as it was."),
            "rejected" => format!(
                "{element} is a {kind} field and did not take that value; it shows \"{shows}\"."
            ),
            "editable" => format!(
                "{element} is an editable <{tag}>, not a form field: click it and type instead."
            ),
            _ => format!(
                "{element} is a <{tag}>, not a form field form_input can set: use a text field, text area, checkbox, radio button or select."
            ),
        }
    }
}

/// Clicks or hovers over `target`, holding `modifiers`.
pub(super) async fn point(
    open: &mut OpenTab,
    pointer: Pointer,
    target: &Target,
    modifiers: Modifiers,
) -> Result<String, ToolError> {
    let (x, y) = match target {
        Target::Point { x, y } => (f64::from(*x), f64::from(*y)),
        Target::Ref(element) => element_point(open, element).await?,
    };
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
    open.call(&mouse(MouseEventKind::Moved, None, None)).await?;
    if let Pointer::Click { button, count } = pointer {
        for click in 1..=count {
            for kind in [MouseEventKind::Pressed, MouseEventKind::Released] {
                open.call(&mouse(kind, Some(button), Some(click))).await?;
            }
        }
    }
    let what = match target {
        Target::Ref(element) => format!("element {element}"),
        Target::Point { x, y } => format!("({x}, {y})"),
    };
    let done = match pointer {
        Pointer::Hover => format!("Hovered over {what}."),
        Pointer::Click { button, count } => {
            let verb = match (button, count) {
                (MouseButton::Left, 1) => "Clicked",
                (MouseButton::Left, 2) => "Double-clicked",
                (MouseButton::Left, _) => "Triple-clicked",
                (MouseButton::Right, _) => "Right-clicked",
                (MouseButton::Middle, _) => "Middle-clicked",
            };
            let at = if matches!(target, Target::Point { .. }) {
                " at"
            } else {
                ""
            };
            format!("{verb}{at} {what}.")
        }
    };
    settle(open, watch, done).await
}

/// Types `text` at the page's focus.
pub(super) async fn type_text(open: &mut OpenTab, text: &str) -> Result<String, ToolError> {
    let watch = open.watch();
    for step in keys::typing(text) {
        match step {
            Typed::Key(key) => {
                let chord = Chord {
                    modifiers: Modifiers::NONE,
                    key,
                };
                press(open, &chord).await?;
            }
            Typed::Text(text) => {
                open.call(&InsertText { text }).await?;
            }
        }
    }
    let count = text.chars().count();
    settle(open, watch, format!("Typed {count} characters.")).await
}

/// Presses `chords` in turn, `repeat` times over.
pub(super) async fn press_keys(
    open: &mut OpenTab,
    text: &str,
    chords: &[Chord],
    repeat: u8,
) -> Result<String, ToolError> {
    let watch = open.watch();
    for _ in 0..repeat {
        for chord in chords {
            press(open, chord).await?;
        }
    }
    let times = match repeat {
        1 => String::new(),
        repeat => format!(" {repeat} times"),
    };
    settle(open, watch, format!("Pressed {text}{times}.")).await
}

/// Sets the form field `element` names to `value`.
pub(super) async fn form_input(
    open: &mut OpenTab,
    element: &str,
    value: &Value,
) -> Result<String, ToolError> {
    let node = open.node(element).await?;
    let watch = open.watch();
    let answer = open
        .call_on(node, element, SET_VALUE, vec![value.clone()])
        .await?;
    let answer: SetValue = serde_json::from_value(answer)
        .map_err(|error| execution(format!("the browser answered oddly: {error}")))?;
    let shown = match answer {
        SetValue::Set { set } => set,
        SetValue::Refused(refusal) => return Err(execution(refusal.message(element))),
    };
    let shown = match shown {
        Value::String(text) => format!("\"{text}\""),
        other => other.to_string(),
    };
    settle(open, watch, format!("Set {element} to {shown}.")).await
}

/// The point to click `element` at: the center of the part of its box in
/// the viewport, once scrolled into view, if nothing covers it there.
async fn element_point(open: &mut OpenTab, element: &str) -> Result<(f64, f64), ToolError> {
    let node = open.node(element).await?;
    open.scroll_into_view(node, element).await?;
    let (x, y) = visible_center(open, node, element).await?;
    let covered = open
        .call_on(node, element, UNCOVERED, vec![json!(x), json!(y)])
        .await?;
    match covered {
        Value::Null => Ok((x, y)),
        Value::String(cover) => Err(execution(format!(
            "{element} is covered by {cover} at ({x:.0}, {y:.0}), which would get the click instead. Close or move what covers it, or click by coordinate."
        ))),
        other => Err(execution(format!("the browser answered oddly: {other}"))),
    }
}

async fn visible_center(
    open: &OpenTab,
    node: BackendNodeId,
    element: &str,
) -> Result<(f64, f64), ToolError> {
    let quads = match open
        .call(&GetContentQuads {
            backend_node_id: node,
        })
        .await
    {
        Ok(quads) => quads.quads,
        // A node that is not drawn has no quads.
        Err(_) => Vec::new(),
    };
    let (width, height) = (f64::from(VIEWPORT.width), f64::from(VIEWPORT.height));
    quads
        .iter()
        .find_map(|quad| {
            let xs = [quad[0], quad[2], quad[4], quad[6]];
            let ys = [quad[1], quad[3], quad[5], quad[7]];
            let left = xs.iter().copied().fold(f64::INFINITY, f64::min).max(0.0);
            let right = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max).min(width);
            let top = ys.iter().copied().fold(f64::INFINITY, f64::min).max(0.0);
            let bottom = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max).min(height);
            // At least a pixel each way, so the point is on the element.
            (right - left >= 1.0 && bottom - top >= 1.0)
                .then(|| ((left + right) / 2.0, (top + bottom) / 2.0))
        })
        .ok_or_else(|| {
            execution(format!(
                "{element} is not visible in the viewport, so it cannot be clicked: it may be hidden or have no size. Use read_page or screenshot to find what to click."
            ))
        })
}

/// Presses `chord`: its modifiers down in order, the key, then the
/// modifiers up in reverse. A shortcut sends its key's text too: Chrome
/// typed nothing for ctrl+a sent with text "a", and selected all.
async fn press(open: &OpenTab, chord: &Chord) -> Result<(), ToolError> {
    let held: Vec<_> = MODIFIERS
        .into_iter()
        .filter(|(modifier, ..)| chord.modifiers.contains(*modifier))
        .collect();
    let mut modifiers = Modifiers::NONE;
    for (modifier, key, code, key_code) in &held {
        modifiers = modifiers.with(*modifier);
        open.call(&key_event(
            KeyEventKind::RawKeyDown,
            key,
            code,
            *key_code,
            None,
            modifiers,
        ))
        .await?;
    }
    let text = chord.key.text.clone();
    let down = if text.is_some() {
        KeyEventKind::KeyDown
    } else {
        KeyEventKind::RawKeyDown
    };
    let key = &chord.key;
    open.call(&key_event(
        down,
        &key.key,
        key.code,
        key.key_code,
        text,
        modifiers,
    ))
    .await?;
    open.call(&key_event(
        KeyEventKind::KeyUp,
        &key.key,
        key.code,
        key.key_code,
        None,
        modifiers,
    ))
    .await?;
    for (modifier, key, code, key_code) in held.iter().rev() {
        modifiers = modifiers.without(*modifier);
        open.call(&key_event(
            KeyEventKind::KeyUp,
            key,
            code,
            *key_code,
            None,
            modifiers,
        ))
        .await?;
    }
    Ok(())
}

fn key_event(
    kind: KeyEventKind,
    key: &str,
    code: &str,
    key_code: u32,
    text: Option<String>,
    modifiers: Modifiers,
) -> DispatchKeyEvent {
    DispatchKeyEvent {
        kind,
        key: key.to_owned(),
        code: code.to_owned(),
        text,
        windows_virtual_key_code: key_code,
        modifiers,
    }
}

/// Waits for the input sent since `watch` began to take effect, then
/// returns `done`, with a note when the page it led to did not load.
async fn settle(open: &mut OpenTab, watch: Watch, done: String) -> Result<String, ToolError> {
    let drawn = async {
        // A page that cannot run the script has acted all the same.
        let _ = open.evaluate(NEXT_FRAMES).await;
    };
    match watch.settle(drawn, NAVIGATION_LIMIT).await {
        Ok(Effect::Stayed | Effect::Navigated) => Ok(done),
        Err(LoadError::TimedOut(limit)) => Ok(format!(
            "{done} The page it led to was still loading after {} s, so its loading was stopped. Use screenshot or read_page to see what loaded.",
            limit.as_secs()
        )),
        Err(LoadError::Closed) => Err(execution(format!(
            "{done} Then the tab closed, or the browser exited."
        ))),
        Err(error @ (LoadError::Cdp(_) | LoadError::Failed(_) | LoadError::NoHistory(_))) => Err(
            execution(format!("{done} Then the browser could not tell what it did: {error}")),
        ),
    }
}

#[cfg(test)]
#[path = "actions_live_tests.rs"]
mod live_tests;
