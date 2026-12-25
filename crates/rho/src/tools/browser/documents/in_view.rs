//! Reads the part of the accessibility tree that the viewport shows, without
//! the rest of it.
//!
//! The browser takes far longer to describe a long page's tree than to say
//! where its nodes are, so the boxes come first, and then only the nodes with
//! one in the viewport are asked for, each by itself. A box can be outside all
//! those around it, or its element assigned to a slot, so the nodes above come
//! from the tree itself, in a second round where some are missing.
//!
//! Where this would not save time, or where the page changed between its calls,
//! there is no answer, and the whole tree has to be read. A call that fails, on
//! the other hand, fails the read: the whole tree would be asked for on the same
//! connection.

use super::super::snapshot::{Rect, View};
use futures_util::future::join_all;
use rho_browser::cdp::accessibility::{
    AxNode, Disable, Enable, GetAxNodeAndAncestors, GetPartialAxTree,
};
use rho_browser::cdp::dom::GetContentQuads;
use rho_browser::cdp::dom_snapshot::{CaptureSnapshot, Snapshot};
use rho_browser::cdp::{AxNodeId, BackendNodeId, FrameId};
use rho_browser::{CdpError, PageSession};
use std::collections::{HashMap, HashSet};

/// A document to read.
pub(super) struct Wanted<'a> {
    pub(super) frame: &'a FrameId,
    /// The part of its viewport that shows.
    pub(super) shown: Rect,
    /// A node to have even if it does not show, if it is in the tree.
    pub(super) start: Option<BackendNodeId>,
}

/// The part of a document's tree that shows, root first, and what it was
/// chosen by.
pub(super) struct Part {
    pub(super) tree: Vec<AxNode>,
    pub(super) view: View,
}

/// What to ask the browser about one document.
struct Ask {
    view: View,
    /// How many DOM nodes the document has.
    size: usize,
    /// The document's own node first.
    nodes: Vec<BackendNodeId>,
    /// Those of `nodes` whose ancestors to ask for too.
    climbs: Vec<BackendNodeId>,
}

/// The parts that show of the documents `wanted`, which `session` serves, in
/// that order. `None` when the whole trees have to be read instead.
pub(super) async fn read(
    session: &PageSession,
    wanted: &[Wanted<'_>],
) -> Result<Option<Vec<Part>>, CdpError> {
    let snapshot = session.call(&CaptureSnapshot::default()).await?;
    let asks = choose(&snapshot, wanted);
    // It can be large.
    drop(snapshot);
    match asks {
        Some(asks) => parts(session, asks).await,
        None => Ok(None),
    }
}

/// What to ask about the documents `wanted`. `None` when `snapshot` lacks one.
fn choose(snapshot: &Snapshot, wanted: &[Wanted<'_>]) -> Option<Vec<Ask>> {
    let asks = wanted.iter().map(|wanted| {
        let document = snapshot.document(wanted.frame)?;
        let all = &document.nodes.backend_node_id;
        let root = *all.first()?;
        let view = View::of(document, wanted.shown);
        let mut nodes = vec![root];
        nodes.extend(view.shown().chain(wanted.start).filter(|it| *it != root));
        Some(Ask {
            view,
            size: all.len(),
            nodes,
            climbs: Vec::new(),
        })
    });
    asks.collect()
}

/// The answers to `asks`. `None` when they would not save time, or the page
/// changed since they were chosen.
async fn parts(session: &PageSession, mut asks: Vec<Ask>) -> Result<Option<Vec<Part>>, CdpError> {
    // The second round has the ancestors that the first one lacked. It asks for
    // everything again, since a node without a DOM node gets another id each
    // time accessibility is turned on.
    for _ in 0..2 {
        if !is_faster(&asks) {
            return Ok(None);
        }
        let answers = ask(session, &asks).await?;
        if !still_drawn(session, &asks, &answers).await? {
            return Ok(None);
        }
        for (ask, nodes) in asks.iter_mut().zip(&answers) {
            ask.climbs = without_parent(nodes);
        }
        if asks.iter().all(|ask| ask.climbs.is_empty()) {
            let parts = asks.into_iter().zip(answers).map(|(ask, nodes)| {
                Some(Part {
                    tree: linked(ask.nodes[0], nodes)?,
                    view: ask.view,
                })
            });
            return Ok(parts.collect());
        }
    }
    Ok(None)
}

/// The most to ask for at once, in nodes, with the ancestors of one counted as
/// ten as in [`is_faster`]. 2,000 nodes took 0.2 s, so that both rounds fit
/// well into the 2 s that a frame has. 8,000 took 3.8 s, and 16,000 more than
/// the 10 s of the page, which was then lost to a frame that large
/// (chrome-headless-shell 158, Linux).
const MOST: usize = 2_000;

/// Whether the browser answers `asks` sooner than it describes the whole trees
/// of their documents. A tree took it 16 to 32 µs per DOM node. Nodes asked for
/// at once took 57 µs each when they were 500, 60 when 1,000, 110 when 2,000 and
/// 180 when 4,000. The ancestors of one took 80 to 400 µs, 7 to 42 levels deep
/// (chrome-headless-shell 158, Linux).
fn is_faster(asks: &[Ask]) -> bool {
    let whole: usize = asks.iter().map(|ask| ask.size).sum();
    let cost = |ask: &Ask| ask.nodes.len() + 10 * ask.climbs.len();
    let asked: usize = asks.iter().map(cost).sum();
    asked <= MOST && 2 * asked + asked * asked / 500 < whole
}

/// The tree's nodes for each of `asks`, without those that have no place in it.
async fn ask(session: &PageSession, asks: &[Ask]) -> Result<Vec<Vec<AxNode>>, CdpError> {
    let questions = asks.iter().flat_map(|ask| {
        let nodes = ask.nodes.iter().copied().map(Question::Node);
        nodes.chain(ask.climbs.iter().copied().map(Question::Above))
    });
    // Accessibility has to be on for all of them, and must not stay on when a
    // read is given up. These are sent in order, and all of them before the
    // first wait: unconstrained, and in one list, since lists in a list of more
    // than 30 yield before each was started.
    let calls = async {
        tokio::join!(
            session.call(&Enable {}),
            join_all(questions.map(|question| question.answer(session))),
            session.call(&Disable {}),
        )
    };
    let (on, answers, off) = tokio::task::unconstrained(calls).await;
    on?;
    off?;
    let mut answers = answers.into_iter();
    asks.iter()
        .map(|ask| {
            let mut seen = HashSet::new();
            let mut nodes = Vec::with_capacity(ask.nodes.len());
            for answer in answers.by_ref().take(ask.nodes.len() + ask.climbs.len()) {
                for node in answer? {
                    let is_root = node.backend_dom_node_id == Some(ask.nodes[0]);
                    let placed = is_root || node.parent_id.is_some();
                    if placed && seen.insert(node.node_id.clone()) {
                        nodes.push(node);
                    }
                }
            }
            Ok(nodes)
        })
        .collect()
}

enum Question {
    /// What the tree has for a node.
    Node(BackendNodeId),
    /// The same, and for all above it.
    Above(BackendNodeId),
}

impl Question {
    /// The nodes of the answer; none when the browser no longer knows the node.
    async fn answer(self, session: &PageSession) -> Result<Vec<AxNode>, CdpError> {
        let answer = match self {
            Self::Node(node) => session.call(&GetPartialAxTree::of(node)).await,
            Self::Above(node) => {
                let above = GetAxNodeAndAncestors {
                    backend_node_id: node,
                };
                session.call(&above).await
            }
        };
        match answer {
            Ok(tree) => Ok(tree.nodes),
            Err(CdpError::Protocol { .. }) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }
}

/// Whether everything that had a box in the viewport still has one. If not, the
/// page may show something else in its place, which `asks` do not know of. Only
/// nodes that `answers` lack or ignore can have lost theirs.
async fn still_drawn(
    session: &PageSession,
    asks: &[Ask],
    answers: &[Vec<AxNode>],
) -> Result<bool, CdpError> {
    let mut doubtful = Vec::new();
    for (ask, nodes) in asks.iter().zip(answers) {
        let sound: HashSet<_> = nodes
            .iter()
            .filter(|node| !node.ignored)
            .filter_map(|node| node.backend_dom_node_id)
            .collect();
        doubtful.extend(ask.view.shown().filter(|node| !sound.contains(node)));
    }
    let boxes = join_all(doubtful.into_iter().map(|node| async move {
        let boxes = GetContentQuads {
            backend_node_id: node,
        };
        match session.call(&boxes).await {
            Ok(boxes) => Ok(!boxes.quads.is_empty()),
            Err(CdpError::Protocol { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }));
    for drawn in boxes.await {
        if !drawn? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One of `nodes` below each parent that is not among them.
fn without_parent(nodes: &[AxNode]) -> Vec<BackendNodeId> {
    let mut known: HashSet<&AxNodeId> = nodes.iter().map(|node| &node.node_id).collect();
    nodes
        .iter()
        .filter(|node| node.parent_id.as_ref().is_some_and(|it| known.insert(it)))
        .filter_map(|node| node.backend_dom_node_id)
        .collect()
}

/// The tree that `nodes` make up below the document `root`. The node above may
/// not list one that is ignored, which the whole tree lacks too. `None` when
/// that happens to another, since the page moved or replaced it between the
/// answers, or without a root.
fn linked(root: BackendNodeId, nodes: Vec<AxNode>) -> Option<Vec<AxNode>> {
    let top = nodes
        .iter()
        .find(|node| node.backend_dom_node_id == Some(root))?;
    let mut stack = vec![top.node_id.clone()];
    let mut unplaced: HashMap<AxNodeId, AxNode> = nodes
        .into_iter()
        .map(|node| (node.node_id.clone(), node))
        .collect();
    let mut tree = Vec::with_capacity(unplaced.len());
    while let Some(id) = stack.pop() {
        if let Some(node) = unplaced.remove(&id) {
            stack.extend(node.child_ids.iter().rev().cloned());
            tree.push(node);
        }
    }
    let changed = unplaced.values().any(|node| !node.ignored);
    (!changed).then_some(tree)
}

// Its fixture turns site isolation on with a shell script.
#[cfg(all(test, unix))]
#[path = "in_view_tests.rs"]
mod tests;
