//! The `DOM` domain.

use super::runtime::{ExecutionContextId, RemoteObject, RemoteObjectId};
use super::{BackendNodeId, Command, Empty, FrameId};
use serde::{Deserialize, Serialize};

/// `DOM.scrollIntoViewIfNeeded`: scrolls a node into view unless it is in
/// view already. Fails when the node no longer exists.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrollIntoViewIfNeeded {
    pub backend_node_id: BackendNodeId,
}

impl Command for ScrollIntoViewIfNeeded {
    const METHOD: &'static str = "DOM.scrollIntoViewIfNeeded";
    type Response = Empty;
}

/// `DOM.getContentQuads`: the boxes a node is drawn in, in CSS pixels from
/// the viewport's top left. Fails for a node that is not drawn, such as one
/// with `display: none`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetContentQuads {
    pub backend_node_id: BackendNodeId,
}

/// A box as its four corners, `[x1, y1, x2, y2, x3, y3, x4, y4]`, clockwise
/// from the top left.
pub type Quad = [f64; 8];

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ContentQuads {
    /// An inline node wrapped over several lines has one per line.
    pub quads: Vec<Quad>,
}

impl Command for GetContentQuads {
    const METHOD: &'static str = "DOM.getContentQuads";
    type Response = ContentQuads;
}

/// `DOM.resolveNode`: a handle to a node in a JavaScript world, for
/// [`CallFunctionOn`](super::runtime::CallFunctionOn).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveNode {
    pub backend_node_id: BackendNodeId,
    pub execution_context_id: ExecutionContextId,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ResolvedNode {
    pub object: RemoteObject,
}

impl Command for ResolveNode {
    const METHOD: &'static str = "DOM.resolveNode";
    type Response = ResolvedNode;
}

/// `DOM.setFileInputFiles`: sets the files of an `<input type="file">`,
/// which the browser reads from `files`, paths on its own machine, and
/// fires the input's `input` and `change` events. An input without
/// `multiple` keeps only the first file. Fails for any other node.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetFileInputFiles {
    pub files: Vec<String>,
    pub object_id: RemoteObjectId,
}

impl Command for SetFileInputFiles {
    const METHOD: &'static str = "DOM.setFileInputFiles";
    type Response = Empty;
}

/// `DOM.getNodeForLocation`: the node a click at a point of the document
/// lands on, in CSS pixels from the document's top left, not the viewport's.
/// It looks into frames that share the session's process and stops at the
/// element of any other. Fails where there is no node.
#[derive(Debug, Clone, Serialize)]
pub struct GetNodeForLocation {
    pub x: i64,
    pub y: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeForLocation {
    pub backend_node_id: BackendNodeId,
    /// The frame whose document has the node.
    pub frame_id: FrameId,
}

impl Command for GetNodeForLocation {
    const METHOD: &'static str = "DOM.getNodeForLocation";
    type Response = NodeForLocation;
}

/// `DOM.describeNode`.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum DescribeNode {
    Node { backend_node_id: BackendNodeId },
    Object { object_id: RemoteObjectId },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DescribedNode {
    pub node: NodeDescription,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeDescription {
    /// For the element of a frame, the frame inside it; for a document's root
    /// element, the document's own.
    #[serde(default)]
    pub frame_id: Option<FrameId>,
    #[serde(default)]
    pub shadow_roots: Vec<ShadowRoot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ShadowRoot {
    /// `open`, `closed` or the browser's own `user-agent`.
    #[serde(rename = "shadowRootType", default)]
    pub kind: String,
}

impl Command for DescribeNode {
    const METHOD: &'static str = "DOM.describeNode";
    type Response = DescribedNode;
}

/// `DOM.getBoxModel`: a node's boxes, in CSS pixels from the top left of the
/// viewport of the session's outermost frame.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetBoxModel {
    pub backend_node_id: BackendNodeId,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BoxModelResult {
    pub model: BoxModel,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BoxModel {
    /// Inside the border and padding, as the page's transforms draw it: for
    /// the element of a frame, where the frame's viewport is.
    pub content: Quad,
}

impl Command for GetBoxModel {
    const METHOD: &'static str = "DOM.getBoxModel";
    type Response = BoxModelResult;
}

/// `DOM.getFrameOwner`: the element that holds a frame, asked of the session
/// that serves the document around it. The frame's own refuses.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetFrameOwner {
    pub frame_id: FrameId,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameOwner {
    pub backend_node_id: BackendNodeId,
}

impl Command for GetFrameOwner {
    const METHOD: &'static str = "DOM.getFrameOwner";
    type Response = FrameOwner;
}
