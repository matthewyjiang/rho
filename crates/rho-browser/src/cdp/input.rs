//! The `Input` domain.

use super::{Command, Empty, EventKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `Input.dispatchMouseEvent`. It answers once the renderer has the event,
/// which may be before the page acts on it: a wheel event scrolls the page
/// a frame or more later.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchMouseEvent {
    #[serde(rename = "type")]
    pub kind: MouseEventKind,
    /// Where, in CSS pixels from the viewport's top left.
    pub x: f64,
    pub y: f64,
    /// The button pressed or released; none for a move or a wheel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub button: Option<MouseButton>,
    /// Which click of a run this press or release is: 2 for the second of
    /// a double click.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click_count: Option<u32>,
    #[serde(skip_serializing_if = "Modifiers::is_empty")]
    pub modifiers: Modifiers,
    /// How far a wheel event scrolls, in CSS pixels; positive is right
    /// and down.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta_x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta_y: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum MouseEventKind {
    #[serde(rename = "mouseMoved")]
    Moved,
    #[serde(rename = "mousePressed")]
    Pressed,
    #[serde(rename = "mouseReleased")]
    Released,
    #[serde(rename = "mouseWheel")]
    Wheel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

impl Command for DispatchMouseEvent {
    const METHOD: &'static str = "Input.dispatchMouseEvent";
    type Response = Empty;
}

/// `Input.setInterceptDrags`: from now on the browser starts no drag and drop
/// that the session's page or a frame in it begins, and reports
/// [`DragIntercepted`] instead. It lasts across loads and crashes. The document
/// it began in ignores the mouse and the keyboard until a [`DispatchDragEvent`]
/// ends it.
#[derive(Debug, Clone, Serialize)]
pub struct SetInterceptDrags {
    pub enabled: bool,
}

impl Command for SetInterceptDrags {
    const METHOD: &'static str = "Input.setInterceptDrags";
    type Response = Empty;
}

/// `Input.dragIntercepted`, on the page's session whichever frame it began in.
/// May come after the answer to the move that began it.
#[derive(Debug, Clone, Deserialize)]
pub struct DragIntercepted {
    pub data: DragData,
}

impl EventKind for DragIntercepted {
    const METHOD: &'static str = "Input.dragIntercepted";
}

/// What is dragged, without the files the browser may name.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DragData {
    items: Vec<Value>,
    /// Which effects the source allows, as a bit field; -1 for all.
    drag_operations_mask: i32,
}

/// `Input.dispatchDragEvent`: carries on an intercepted drag and drop. Only the
/// document that got [`DragEventKind::Enter`] takes the rest, and lets no frame
/// of another origin have it (chrome-headless-shell 158).
#[derive(Debug, Clone, Serialize)]
pub struct DispatchDragEvent {
    #[serde(rename = "type")]
    pub kind: DragEventKind,
    pub x: f64,
    pub y: f64,
    pub data: DragData,
    #[serde(skip_serializing_if = "Modifiers::is_empty")]
    pub modifiers: Modifiers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DragEventKind {
    #[serde(rename = "dragEnter")]
    Enter,
    #[serde(rename = "dragOver")]
    Over,
    #[serde(rename = "drop")]
    Drop,
    /// Ends it for the document it began in, with no drop. After a drop in
    /// another document, that one may hear a second `dragend`.
    #[serde(rename = "dragCancel")]
    Cancel,
}

impl Command for DispatchDragEvent {
    const METHOD: &'static str = "Input.dispatchDragEvent";
    type Response = Empty;
}

/// The modifier keys held during an input event, as the protocol's bit
/// field.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Modifiers(u8);

impl Modifiers {
    pub const NONE: Self = Self(0);
    pub const ALT: Self = Self(1);
    pub const CTRL: Self = Self(2);
    pub const META: Self = Self(4);
    pub const SHIFT: Self = Self(8);

    pub fn is_empty(&self) -> bool {
        self.0 == 0
    }

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    #[must_use]
    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

/// `Input.dispatchKeyEvent`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchKeyEvent {
    #[serde(rename = "type")]
    pub kind: KeyEventKind,
    /// The key's value, such as `a`, `A` or `Enter`, as `KeyboardEvent.key`.
    pub key: String,
    /// The physical key, such as `KeyA`, as `KeyboardEvent.code`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The text the key inserts, for a [`KeyEventKind::KeyDown`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The legacy `KeyboardEvent.keyCode`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows_virtual_key_code: Option<u32>,
    #[serde(skip_serializing_if = "Modifiers::is_empty")]
    pub modifiers: Modifiers,
    /// Editing commands to run with the key, such as `selectAll`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum KeyEventKind {
    /// A key press that inserts its `text`.
    #[serde(rename = "keyDown")]
    KeyDown,
    /// A key press that inserts nothing, such as an arrow or a shortcut.
    #[serde(rename = "rawKeyDown")]
    RawKeyDown,
    #[serde(rename = "keyUp")]
    KeyUp,
}

impl Command for DispatchKeyEvent {
    const METHOD: &'static str = "Input.dispatchKeyEvent";
    type Response = Empty;
}

/// `Input.insertText`: inserts text at the focus as an input method would,
/// with no key events, for characters no key on the keyboard types.
#[derive(Debug, Clone, Serialize)]
pub struct InsertText {
    pub text: String,
}

impl Command for InsertText {
    const METHOD: &'static str = "Input.insertText";
    type Response = Empty;
}
