//! The `DOM` domain.

use super::{BackendNodeId, Command, Empty};
use serde::Serialize;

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
