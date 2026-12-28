//! The `DOMSnapshot` domain.

use super::{BackendNodeId, Command, FrameId};
use serde::{Deserialize, Serialize};

/// `DOMSnapshot.captureSnapshot`: the nodes of every document the session
/// serves, and the boxes of those that render, in one call.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSnapshot {
    /// The computed styles to return for each rendered node; none is the
    /// cheapest.
    pub computed_styles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Snapshot {
    /// The outermost frame's document first, then those of the frames inside.
    pub documents: Vec<DocumentSnapshot>,
    /// The strings that the documents name by index.
    #[serde(default)]
    pub strings: Vec<String>,
}

impl Snapshot {
    /// The document that `frame` shows.
    pub fn document(&self, frame: &FrameId) -> Option<&DocumentSnapshot> {
        self.documents.iter().find(|document| {
            let index = usize::try_from(document.frame_id).ok();
            let id = index.and_then(|index| self.strings.get(index));
            id.is_some_and(|id| id == frame.as_str())
        })
    }
}

impl Command for CaptureSnapshot {
    const METHOD: &'static str = "DOMSnapshot.captureSnapshot";
    type Response = Snapshot;
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSnapshot {
    /// The index into [`Snapshot::strings`] of its frame's id; -1 for none.
    pub frame_id: i64,
    pub nodes: NodeTreeSnapshot,
    pub layout: LayoutTreeSnapshot,
    /// How far the document is scrolled, in CSS pixels.
    #[serde(default)]
    pub scroll_offset_x: f64,
    #[serde(default)]
    pub scroll_offset_y: f64,
}

/// The document's nodes, as parallel arrays indexed by node.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeTreeSnapshot {
    /// The document itself first.
    #[serde(default)]
    pub backend_node_id: Vec<BackendNodeId>,
}

/// The rendered nodes' boxes, as parallel arrays indexed by box.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutTreeSnapshot {
    /// The index into [`NodeTreeSnapshot`] of each box's node.
    #[serde(default)]
    pub node_index: Vec<usize>,
    /// Each box as `[x, y, width, height]`, in CSS pixels from the
    /// document's top left.
    #[serde(default)]
    pub bounds: Vec<[f64; 4]>,
}
