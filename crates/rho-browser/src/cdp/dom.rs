//! The `DOM` domain.

use super::runtime::{ExecutionContextId, RemoteObject};
use super::{BackendNodeId, Command, Empty};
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

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ContentQuads {
    /// Each box as its four corners, `[x1, y1, x2, y2, x3, y3, x4, y4]`,
    /// clockwise from the top left. An inline node wrapped over several
    /// lines has one per line.
    pub quads: Vec<[f64; 8]>,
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
    pub backend_node_id: BackendNodeId,
}

impl Command for SetFileInputFiles {
    const METHOD: &'static str = "DOM.setFileInputFiles";
    type Response = Empty;
}
