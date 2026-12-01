//! The `Input` domain.

use super::{Command, Empty};
use serde::Serialize;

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
    /// How far a wheel event scrolls, in CSS pixels; positive is right
    /// and down.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta_x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta_y: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum MouseEventKind {
    #[serde(rename = "mouseWheel")]
    Wheel,
}

impl Command for DispatchMouseEvent {
    const METHOD: &'static str = "Input.dispatchMouseEvent";
    type Response = Empty;
}
