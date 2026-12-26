//! The `Accessibility` domain.

use super::{AxNodeId, BackendNodeId, Command, Empty, FrameId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `Accessibility.getFullAXTree`: a frame's accessibility tree, as a flat list
/// of nodes linked by id, root first. It ends at the elements of the frames
/// inside.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GetFullAxTree {
    /// How many levels below the root to return; all when `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth: Option<u32>,
    /// One of the frames the session serves; its outermost when `None`.
    #[serde(rename = "frameId", skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<FrameId>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AxTree {
    pub nodes: Vec<AxNode>,
}

impl Command for GetFullAxTree {
    const METHOD: &'static str = "Accessibility.getFullAXTree";
    type Response = AxTree;
}

/// `Accessibility.enable`: keep the accessibility tree between calls, which
/// makes them faster and has nodes keep their [`AxNodeId`]s. It slows the page
/// down until [`Disable`].
#[derive(Debug, Clone, Default, Serialize)]
pub struct Enable {}

impl Command for Enable {
    const METHOD: &'static str = "Accessibility.enable";
    type Response = Empty;
}

/// `Accessibility.disable`: undoes [`Enable`].
#[derive(Debug, Clone, Default, Serialize)]
pub struct Disable {}

impl Command for Disable {
    const METHOD: &'static str = "Accessibility.disable";
    type Response = Empty;
}

/// `Accessibility.getPartialAXTree`, without the node's relatives: what the
/// whole tree has for one DOM node. A node with no place in the tree comes back
/// ignored and without a parent; one that is gone may fail the call.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetPartialAxTree {
    backend_node_id: BackendNodeId,
    fetch_relatives: bool,
}

impl GetPartialAxTree {
    pub fn of(node: BackendNodeId) -> Self {
        Self {
            backend_node_id: node,
            fetch_relatives: false,
        }
    }
}

impl Command for GetPartialAxTree {
    const METHOD: &'static str = "Accessibility.getPartialAXTree";
    type Response = AxTree;
}

/// `Accessibility.getAXNodeAndAncestors`: a DOM node and all above it in the
/// tree. Fails unless accessibility is on, see [`Enable`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetAxNodeAndAncestors {
    pub backend_node_id: BackendNodeId,
}

impl Command for GetAxNodeAndAncestors {
    const METHOD: &'static str = "Accessibility.getAXNodeAndAncestors";
    type Response = AxTree;
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxNode {
    pub node_id: AxNodeId,
    /// Left out of the tree a screen reader sees, such as a wrapper `div` or
    /// a hidden element. Its children may still be in it.
    pub ignored: bool,
    /// Such as `link`, `button`, `heading` or `StaticText`.
    #[serde(default)]
    pub role: Option<AxValue>,
    #[serde(default)]
    pub name: Option<AxValue>,
    #[serde(default)]
    pub value: Option<AxValue>,
    #[serde(default)]
    pub description: Option<AxValue>,
    /// States and attributes, such as `checked`, `disabled` or `level`.
    #[serde(default)]
    pub properties: Vec<AxProperty>,
    #[serde(default)]
    pub child_ids: Vec<AxNodeId>,
    #[serde(default)]
    pub parent_id: Option<AxNodeId>,
    /// The DOM node it describes; `None` for nodes with no DOM node of
    /// their own, such as a text run's line boxes.
    #[serde(default, rename = "backendDOMNodeId")]
    pub backend_dom_node_id: Option<BackendNodeId>,
}

/// A role, name, value or property value.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AxValue {
    /// Such as `role`, `computedString`, `boolean`, `tristate` or `integer`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub value: Option<Value>,
}

impl AxValue {
    /// The value, when it is a string.
    pub fn as_str(&self) -> Option<&str> {
        self.value.as_ref().and_then(Value::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AxProperty {
    pub name: String,
    pub value: AxValue,
}
