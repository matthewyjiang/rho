//! A tab's frames, and which of them an input goes to.
//!
//! A frame that shares the page's process answers on the tab's own session.
//! Chrome may run others in processes of their own, as it does every frame
//! from another site with site isolation on, and such a frame answers only on
//! a session of its own, which also serves the frames inside it that share its
//! process. Those sessions are [`Capture`](crate::capture::Capture)'s, which
//! attaches to each such frame as it gets its process. So a tab capture
//! does not cover knows only the frames in the page's process, and
//! [`Tab::frame_at`] and [`Tab::focused_frame`] fail where another one gets
//! the input.
//!
//! Scripts here run in rho's isolated world, where the page's scripts change
//! nothing. Elements still can: `<img name=hasFocus>` hides
//! `document.hasFocus`, so scripts take what they need from the prototypes.
//! The browser names a world by a number that a frame's next process uses
//! again, for one of the page's own worlds, which could then answer as it
//! likes. So each script gets its world anew, and its answer counts only if
//! the frame still shows the same document after it.

use crate::cdp::dom::{
    DescribeNode, GetBoxModel, GetContentQuads, GetFrameOwner, GetNodeForLocation, Quad,
    ResolveNode,
};
use crate::cdp::page::{CreateIsolatedWorld, FrameTree, GetFrameTree};
use crate::cdp::runtime::{
    CallArgument, CallFunctionOn, Evaluate, Evaluated, ExecutionContextId, ReleaseObject,
    RemoteObject, RemoteObjectId,
};
use crate::cdp::{BackendNodeId, Command, FrameId};
use crate::tab::Tab;
use crate::{CdpError, Crash, PageSession};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinSet;

/// How long the frames beside each other have to say which one has the
/// keyboard focus, once the document around them says that one may. 19 frames
/// took 1.3 ms, 400 up to 290 (chrome-headless-shell 158, Linux). Only a frame
/// stuck in a script takes longer, and the focus is then likely elsewhere.
const FOCUS_LIMIT: Duration = Duration::from_secs(1);

/// One document of one frame. A frame keeps its id when it navigates, and its
/// new document's nodes may have the numbers of the old one's.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DocumentId {
    pub frame: FrameId,
    pub loader: String,
}

/// A frame of a tab, the page itself included, as it was when listed.
#[derive(Debug, Clone)]
pub struct Frame {
    pub document: DocumentId,
    /// The frame around it; `None` for the page.
    pub parent: Option<FrameId>,
    /// Such as `about:srcdoc` for one whose document its parent wrote.
    pub url: String,
    session: PageSession,
}

/// Whose document a frame shows, as its scripts see it: a sandboxed frame has
/// no origin of its own, whatever its URL, an `about:srcdoc` one its parent's,
/// and an `about:blank` one that of whoever sent it there, maybe itself.
#[derive(Debug, Clone)]
pub enum Origin {
    /// Such as `https://example.com`.
    Of(String),
    Opaque,
}

impl Origin {
    /// Whether both are the same site's. An opaque one is like no other.
    pub fn is_same(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Of(one), Self::Of(other)) if one == other)
    }
}

/// Every frame of a tab.
#[derive(Debug)]
pub struct Frames {
    /// The page first, and each frame after the one around it when both share
    /// a process.
    pub frames: Vec<Frame>,
    /// Frames with a process of their own that did not answer in time, or not
    /// as they should.
    pub silent: Vec<Silent>,
    /// Whether frames with a process of their own are known at all, which
    /// takes a capture of the tab.
    pub isolated_known: bool,
}

/// A frame that did not say what it shows. What is inside it, and in the same
/// process, is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Silent {
    pub frame: FrameId,
    /// The frame around it.
    pub parent: FrameId,
    /// Set when it cannot answer until the page loads again.
    pub crash: Option<Crash>,
}

impl Frames {
    /// The frame that shows `document` now, with those around it. `None` once
    /// it shows another, or when one around it is not known.
    pub fn path(&self, document: &DocumentId) -> Option<FramePath> {
        path(&self.frames, document)
    }

    /// Why `document`, which one of the silent frames may show, is not known.
    fn why_silent(&self, document: &DocumentId) -> FrameError {
        let own = self.silent.iter().find(|it| it.frame == document.frame);
        match own.and_then(|it| it.crash.clone()) {
            Some(crash) => FrameError::Crashed(crash),
            // Also one inside a frame that died, as that cannot be told from
            // one the page removed.
            None => FrameError::Unanswered,
        }
    }
}

fn path(frames: &[Frame], document: &DocumentId) -> Option<FramePath> {
    let mut outward = vec![frames.iter().find(|it| it.document == *document)?];
    while let Some(parent) = &outward[outward.len() - 1].parent {
        outward.push(find(frames, parent)?);
    }
    Some(FramePath(outward.into_iter().rev().cloned().collect()))
}

/// A frame, and the frames around it.
#[derive(Debug, Clone)]
pub struct FramePath(Vec<Frame>);

impl FramePath {
    /// The tab's page.
    pub fn page(&self) -> &Frame {
        self.0.first().expect("a path starts at the page")
    }

    pub fn frame(&self) -> &Frame {
        self.0.last().expect("a path starts at the page")
    }

    /// The frame, the one around it, and so on out to the page.
    pub fn outward(&self) -> impl Iterator<Item = &Frame> {
        self.0.iter().rev()
    }

    /// The page, the frame in it, and so on in to the frame.
    pub fn frames(&self) -> &[Frame] {
        &self.0
    }

    /// Where the tab draws `node`, of the path's last frame.
    pub async fn drawn(&self, node: BackendNodeId) -> Result<Drawn, CdpError> {
        let content = GetContentQuads {
            backend_node_id: node,
        };
        let mut drawn = Drawn {
            quads: self.frame().session.call(&content).await?.quads,
            frames: Vec::new(),
        };
        for pair in self.0.windows(2).rev() {
            let [around, inside] = pair else {
                unreachable!("windows of two")
            };
            let owner = around.owner_of(&inside.document.frame).await?;
            let area = GetBoxModel {
                backend_node_id: owner,
            };
            let area = around.session.call(&area).await?.model.content;
            // A session gives places in the viewport of its outermost frame.
            if inside.session.session_id() != around.session.session_id() {
                let view: View = inside.read(VIEW).await?;
                for quad in drawn.quads.iter_mut().chain(&mut drawn.frames) {
                    *quad = view.spread(quad, &area);
                }
            }
            drawn.frames.push(area);
        }
        Ok(drawn)
    }

    /// Where `(x, y)` of the tab's viewport is in that of the outermost frame
    /// that [`FramePath::frame`]'s session serves, which is what the session
    /// takes input in. The point may be outside it. Fails once a frame around
    /// it shows another document.
    pub async fn inward(&self, x: f64, y: f64) -> Result<(f64, f64), CdpError> {
        let (mut x, mut y) = (x, y);
        for pair in self.0.windows(2) {
            let [around, inside] = pair else {
                unreachable!("windows of two")
            };
            if inside.session.session_id() == around.session.session_id() {
                continue;
            }
            let area = async {
                let owner = around.owner_of(&inside.document.frame).await?;
                let area = GetBoxModel {
                    backend_node_id: owner,
                };
                Ok(around.session.call(&area).await?.model.content)
            };
            let (area, view) = tokio::try_join!(area, inside.read::<View>(VIEW))?;
            (x, y) = view
                .within(&area, x, y)
                .ok_or_else(|| unexpected("the frame has no size".to_owned()))?;
        }
        Ok((x, y))
    }
}

/// Where an element is drawn, in the tab's viewport.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawn {
    /// Its boxes, as in [`ContentQuads`](crate::cdp::dom::ContentQuads).
    pub quads: Vec<Quad>,
    /// The areas of the frames it is in, which show nothing outside them.
    pub frames: Vec<Quad>,
}

/// What a pointer hits.
#[derive(Debug, Clone)]
pub struct Hit {
    pub path: FramePath,
    /// In the document of the path's last frame, closed shadow roots included.
    pub node: BackendNodeId,
}

/// Why the frame that gets an input could not be told.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error(transparent)]
    Cdp(#[from] CdpError),
    /// Such as a frame that is moving to another process.
    #[error("the page's frames are changing, or one of them cannot be reached")]
    Unsettled,
    /// Within a pixel of it, where the browser's rounding decides.
    #[error("the point is on the edge of a frame")]
    Edge,
    #[error("a frame did not say whether it has the keyboard focus")]
    Silent,
    #[error("the frame did not answer in time, or not as it should")]
    Unanswered,
    /// It has a process of its own, or shares one with a frame around it.
    #[error("the frame is gone: {0}")]
    Crashed(Crash),
}

impl FrameError {
    /// `error`, from the frame that `session` serves.
    fn of(error: CdpError, session: &PageSession) -> Self {
        match (error, session.crash()) {
            (CdpError::Crashed { .. }, Some(crash)) => Self::Crashed(crash),
            (error, _) => Self::Cdp(error),
        }
    }
}

/// The element that has a document's keyboard focus, inside open shadow roots
/// too. For what is inside a closed one, or a frame, it is the element that
/// holds that.
const ACTIVE: &str = r##"(() => {
  const active = Object.getOwnPropertyDescriptor(Document.prototype, "activeElement");
  let at = active.get.call(document);
  while (at?.shadowRoot?.activeElement) at = at.shadowRoot.activeElement;
  return at;
})()"##;

/// What [`ACTIVE`] is, and whether the document, or a frame in it, has the
/// focus. The names are the elements that can have a shadow root. `losses`
/// counts how often another document took the focus since this first ran in
/// the document: the browser tells the window, and not of a move within it.
/// The document's own scripts can keep that event from rho, a frame's cannot.
const FOCUS: &str = r##"(at) => ({
  focused: Document.prototype.hasFocus.call(document),
  holder:
    ["embed", "fencedframe", "frame", "iframe", "object"].includes(at?.localName) ? "frame"
    : at?.localName.includes("-") || ["article", "aside", "blockquote", "body", "div", "footer",
        "h1", "h2", "h3", "h4", "h5", "h6", "header", "main", "nav", "p", "section", "span"]
        .includes(at?.localName) ? "host"
    : "element",
  losses: ((losses) => {
    // Each time, as `document.open()` takes listeners away.
    EventTarget.prototype.addEventListener.call(window, "blur", losses.add, true);
    return losses.count;
  })(globalThis[Symbol.for("rho.losses")] ??= {
    count: 0,
    add(event) {
      if (event.isTrusted && event.target === window) globalThis[Symbol.for("rho.losses")].count += 1;
    },
  }),
})"##;

#[derive(Debug, Clone, Copy, Deserialize)]
struct Focus {
    focused: bool,
    holder: Holder,
    losses: u64,
}

/// What [`Frame::held_focus`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldFocus {
    /// Whether an element of this very document has the keyboard focus. Says
    /// no when only [`Tab::focused_frame`] can tell.
    pub holds: bool,
    /// How often another document took it, since the first call about this one.
    pub losses: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Holder {
    /// The document's own element, or none.
    Element,
    /// The element of a frame, so what is inside it has the focus.
    Frame,
    /// An element with a closed shadow root, which may have a frame in it.
    Host,
}

/// How far a document is scrolled, and the size of its viewport.
const VIEW: &str = "({ left: scrollX, top: scrollY, width: innerWidth, height: innerHeight })";

#[derive(Debug, Deserialize)]
struct View {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl View {
    /// `quad` of this viewport, where the tab draws the viewport in `area`.
    fn spread(&self, quad: &Quad, area: &Quad) -> Quad {
        let drawn = Projection::onto(area);
        let mut spread = *quad;
        for [x, y] in spread.as_chunks_mut().0 {
            (*x, *y) = drawn.at(*x / self.width, *y / self.height);
        }
        spread
    }

    /// Where `(x, y)` of the viewport around is in this one, drawn in `area`:
    /// the inverse of [`View::spread`]. `None` for an area of no size.
    fn within(&self, area: &Quad, x: f64, y: f64) -> Option<(f64, f64)> {
        let (right, down) = share(area, x, y)?;
        Some((right * self.width, down * self.height))
    }
}

/// An argument to [`Frame::call_on`].
#[derive(Debug, Clone, PartialEq)]
pub enum Argument {
    Value(Value),
    /// A node of the same document.
    Node(BackendNodeId),
}

impl Frame {
    /// The session that serves the frame, for calls this type does not wrap.
    pub fn session(&self) -> &PageSession {
        &self.session
    }

    /// Runs `expression` in rho's isolated world of the frame and returns its
    /// value, once a promise it returns resolves. Fails if the frame showed
    /// another document when it ran. A frame the browser does not draw may
    /// never answer, so bound the wait.
    pub async fn evaluate(&self, expression: &str) -> Result<Value, CdpError> {
        let result = self.run(expression, /*return_by_value*/ true).await?;
        Ok(result.value.unwrap_or(Value::Null))
    }

    async fn run(&self, expression: &str, return_by_value: bool) -> Result<RemoteObject, CdpError> {
        let evaluated = self.in_world(|world| Evaluate {
            expression: expression.to_owned(),
            context_id: Some(world),
            return_by_value,
            await_promise: true,
            timeout: None,
        });
        let evaluated = evaluated.await?;
        returned(evaluated)
    }

    /// Makes the call that `command` builds for rho's isolated world of the
    /// frame. The answer counts only if the frame still shows the document.
    async fn in_world<C: Command>(
        &self,
        command: impl FnOnce(ExecutionContextId) -> C,
    ) -> Result<C::Response, CdpError> {
        let world = CreateIsolatedWorld {
            frame_id: self.document.frame.clone(),
            world_name: "rho".to_owned(),
        };
        let command = command(self.session.call(&world).await?.execution_context_id);
        // Sent in this order, so the frame is looked at after the call.
        let (answer, now) = tokio::try_join!(
            self.session.call(&command),
            self.session.call(&GetFrameTree {})
        )?;
        if !shows(&now.frame_tree, &self.document) {
            return Err(CdpError::AnotherDocument);
        }
        Ok(answer)
    }

    /// Calls `function` in rho's isolated world of the frame with `node` as
    /// `this`, and returns its value. Fails with [`CdpError::Protocol`] when
    /// the frame no longer has one of the nodes.
    pub async fn call_on(
        &self,
        node: BackendNodeId,
        function: &str,
        arguments: Vec<Argument>,
    ) -> Result<Value, CdpError> {
        let this = self.object(node).await?;
        let mut held = vec![this.clone()];
        let mut passed = Vec::with_capacity(arguments.len());
        for argument in arguments {
            passed.push(match argument {
                Argument::Value(value) => CallArgument::Value(value),
                Argument::Node(node) => {
                    let object = self.object(node).await?;
                    held.push(object.clone());
                    CallArgument::ObjectId(object)
                }
            });
        }
        let called = self
            .session
            .call(&CallFunctionOn {
                function_declaration: function.to_owned(),
                object_id: this,
                arguments: passed,
                return_by_value: true,
                await_promise: false,
            })
            .await;
        for object_id in held {
            // Best effort: the handle goes with the document anyway.
            let _ = self.session.call(&ReleaseObject { object_id }).await;
        }
        Ok(returned(called?)?.value.unwrap_or(Value::Null))
    }

    /// A handle to `node` in rho's isolated world of the frame. Unlike the
    /// node's number, which the next document may use again, it names nothing
    /// once the frame shows another.
    pub async fn object(&self, node: BackendNodeId) -> Result<RemoteObjectId, CdpError> {
        let resolved = self.in_world(|world| ResolveNode {
            backend_node_id: node,
            execution_context_id: world,
        });
        let object = resolved.await?.object.object_id;
        object.ok_or_else(|| unexpected("the node has no object".to_owned()))
    }

    /// The element of this frame's document that holds the frame `inside`.
    pub async fn owner_of(&self, inside: &FrameId) -> Result<BackendNodeId, CdpError> {
        let owner = GetFrameOwner {
            frame_id: inside.clone(),
        };
        Ok(self.session.call(&owner).await?.backend_node_id)
    }

    pub(crate) async fn read<T: DeserializeOwned>(&self, expression: &str) -> Result<T, CdpError> {
        serde_json::from_value(self.evaluate(expression).await?)
            .map_err(|error| unexpected(error.to_string()))
    }

    pub async fn origin(&self) -> Result<Origin, CdpError> {
        let origin: String = self.read("self.origin").await?;
        Ok(match origin.as_str() {
            "null" => Origin::Opaque,
            _ => Origin::Of(origin),
        })
    }

    /// The keyboard focus as this document sees it, while the frame still shows
    /// it. Costs less than [`Tab::focused_frame`].
    pub async fn held_focus(&self) -> Result<HeldFocus, CdpError> {
        let focus = self.focus().await?;
        Ok(HeldFocus {
            holds: focus.focused && focus.holder == Holder::Element,
            losses: focus.losses,
        })
    }

    async fn focus(&self) -> Result<Focus, CdpError> {
        let mut focus: Focus = self.read(&format!("({FOCUS})({ACTIVE})")).await?;
        if focus.holder == Holder::Host {
            focus.holder = self.host().await?;
        }
        Ok(focus)
    }

    /// What [`ACTIVE`] is, when it can have a closed shadow root: no script can
    /// tell whether it does.
    async fn host(&self) -> Result<Holder, CdpError> {
        let active = self.run(ACTIVE, /*return_by_value*/ false).await?;
        let Some(object_id) = active.object_id else {
            return Ok(Holder::Element);
        };
        let described = DescribeNode::Object {
            object_id: object_id.clone(),
        };
        let release = ReleaseObject { object_id };
        // Best effort: the handle goes with the document anyway.
        let (described, _) =
            tokio::join!(self.session.call(&described), self.session.call(&release));
        let node = described?.node;
        Ok(if node.frame_id.is_some() {
            // A frame took the focus since the script that found a host.
            Holder::Frame
        } else if node.shadow_roots.iter().any(|root| root.kind == "closed") {
            Holder::Host
        } else {
            Holder::Element
        })
    }
}

fn returned(evaluated: Evaluated) -> Result<RemoteObject, CdpError> {
    match evaluated.exception_details {
        Some(thrown) => Err(unexpected(thrown.text)),
        None => Ok(evaluated.result),
    }
}

fn unexpected(detail: String) -> CdpError {
    CdpError::Decode {
        method: Evaluate::METHOD.to_owned(),
        detail,
    }
}

/// Whether `tree` has `document`.
fn shows(FrameTree(frames): &FrameTree, document: &DocumentId) -> bool {
    let mut frames = frames.iter();
    frames.any(|it| it.id == document.frame && it.loader_id == document.loader)
}

/// The frames `session` serves, its outermost first, which is in `parent`.
async fn served(session: PageSession, parent: Option<FrameId>) -> Result<Vec<Frame>, CdpError> {
    let FrameTree(tree) = session.call(&GetFrameTree {}).await?.frame_tree;
    let mut outermost = Some(parent);
    let frames = tree.into_iter().map(|frame| Frame {
        document: DocumentId {
            frame: frame.id,
            loader: frame.loader_id,
        },
        parent: outermost.take().unwrap_or(frame.parent_id),
        url: frame.url,
        session: session.clone(),
    });
    Ok(frames.collect())
}

fn find<'a>(frames: &'a [Frame], id: &FrameId) -> Option<&'a Frame> {
    frames.iter().find(|frame| frame.document.frame == *id)
}

impl Tab {
    /// The tab's page as a frame.
    pub async fn page_frame(&self) -> Result<Frame, CdpError> {
        Ok(served(self.page().clone(), /*parent*/ None)
            .await?
            .swap_remove(0))
    }

    /// The frame that shows `document` now, as [`Frames::path`] finds it. Asks
    /// frames in processes of their own, within `limit`, only for a document
    /// that is not in the page's. Fails when one that did not answer may show
    /// it.
    pub async fn path_to(
        &self,
        document: &DocumentId,
        limit: Duration,
    ) -> Result<Option<FramePath>, FrameError> {
        let own = served(self.page().clone(), /*parent*/ None).await?;
        if let Some(path) = path(&own, document) {
            return Ok(Some(path));
        }
        let now = self.frames(limit).await?;
        match now.path(document) {
            None if !now.silent.is_empty() => {
                // It, or a frame around it, did not answer, unless it shows
                // another document.
                match find(&now.frames, &document.frame) {
                    Some(frame) if frame.document != *document => Ok(None),
                    _ => Err(now.why_silent(document)),
                }
            }
            path => Ok(path),
        }
    }

    /// The tab's frames. The page has as long as it takes; `limit` bounds the
    /// frames in processes of their own, all asked at once.
    pub async fn frames(&self, limit: Duration) -> Result<Frames, CdpError> {
        let mut asked = JoinSet::new();
        let isolated = self.isolated_frames();
        let isolated_known = isolated.is_some();
        for (parent, session) in isolated.unwrap_or_default() {
            asked.spawn(async move {
                let id = FrameId::from(session.target_id().as_str());
                let served = served(session.clone(), Some(parent.clone()));
                let frames = tokio::time::timeout(limit, served).await;
                let silent = Silent {
                    frame: id,
                    parent,
                    crash: session.crash(),
                };
                (silent, frames)
            });
        }
        let mut frames = served(self.page().clone(), /*parent*/ None).await?;
        let mut silent = Vec::new();
        while let Some(Ok((unless, answer))) = asked.join_next().await {
            match answer {
                Ok(Ok(served)) => frames.extend(served),
                // It went away meanwhile.
                Ok(Err(CdpError::Detached { .. })) => {}
                Ok(Err(_)) | Err(_) => silent.push(unless),
            }
        }
        Ok(Frames {
            frames,
            silent,
            isolated_known,
        })
    }

    /// The ids of the tab's frames, as far as those in each process say within
    /// `limit`: of a silent process, only the outermost frame's.
    pub async fn frame_ids(&self, limit: Duration) -> Vec<FrameId> {
        let isolated = self.isolated_frames().unwrap_or_default();
        let isolated = isolated.into_iter().map(|(_, session)| session);
        let mut asked = JoinSet::new();
        for session in isolated.chain([self.page().clone()]) {
            asked.spawn(async move {
                let tree = tokio::time::timeout(limit, session.call(&GetFrameTree {})).await;
                match tree {
                    Ok(Ok(tree)) => tree.frame_tree.0.into_iter().map(|it| it.id).collect(),
                    // A target's id is that of its outermost frame.
                    _ => vec![FrameId::from(session.target_id().as_str())],
                }
            });
        }
        asked.join_all().await.concat()
    }

    /// Whether some frame of the tab runs in a process apart from the page's,
    /// or may, as capture does not cover the tab. Asks the browser nothing.
    pub fn may_have_isolated_frames(&self) -> bool {
        self.isolated_frames()
            .is_none_or(|frames| !frames.is_empty())
    }

    /// The frame that gets a pointer at `(x, y)` of the viewport.
    pub async fn frame_at(&self, x: f64, y: f64) -> Result<FramePath, FrameError> {
        self.node_at(x, y).await.map(|hit| hit.path)
    }

    /// What a pointer at `(x, y)` of the viewport hits, whatever the page or a
    /// frame lays over what is there.
    pub async fn node_at(&self, x: f64, y: f64) -> Result<Hit, FrameError> {
        let mut path: Vec<Frame> = Vec::new();
        let mut frames = served(self.page().clone(), /*parent*/ None).await?;
        // In the viewport of the outermost of `frames`.
        let (mut x, mut y) = (x, y);
        let mut view: View = frames[0].read(VIEW).await?;
        loop {
            let session = frames[0].session().clone();
            let hit = session
                .call(&GetNodeForLocation {
                    x: (x + view.left).floor() as i64,
                    y: (y + view.top).floor() as i64,
                })
                .await?;
            // From the frame that was hit out to the outermost.
            let mut outward = Vec::new();
            let mut next = Some(&hit.frame_id);
            while let Some(frame) = next.and_then(|id| find(&frames, id)) {
                outward.push(frame.clone());
                next = frame.parent.as_ref();
            }
            if outward.is_empty() {
                return Err(FrameError::Unsettled);
            }
            path.extend(outward.into_iter().rev());
            let node = DescribeNode::Node {
                backend_node_id: hit.backend_node_id,
            };
            // The browser names a frame's own frame for its root element, and
            // for a frame's element the frame inside.
            let inside = session.call(&node).await?.node.frame_id;
            let Some(inside) = inside.filter(|id| find(&frames, id).is_none()) else {
                return Ok(Hit {
                    path: FramePath(path),
                    node: hit.backend_node_id,
                });
            };
            let (parent, inner) = self
                .isolated_frames()
                .unwrap_or_default()
                .into_iter()
                .find(|(_, session)| session.target_id().as_str() == inside.as_str())
                .ok_or(FrameError::Unsettled)?;
            let drawn = session
                .call(&GetBoxModel {
                    backend_node_id: hit.backend_node_id,
                })
                .await?
                .model
                .content;
            let crashed = |error| FrameError::of(error, &inner);
            frames = served(inner.clone(), Some(parent)).await.map_err(crashed)?;
            view = frames[0].read(VIEW).await?;
            // In the inner frame's viewport.
            let within = |x, y| view.within(&drawn, x, y).ok_or(FrameError::Unsettled);
            let depth = |(x, y): (f64, f64)| x.min(view.width - x).min(y).min(view.height - y);
            let inner = within(x, y)?;
            let deep = depth(inner);
            // The browser rounds the frame's edge to a pixel, its own or a
            // drawn one, which differ in a scaled frame.
            let mut near = deep.abs() < 1.0;
            for (right, down) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                near |= (depth(within(x + right, y + down)?) < 0.0) != (deep < 0.0);
            }
            if near {
                return Err(FrameError::Edge);
            }
            if deep < 0.0 {
                // On its border or padding, which the document around it gets.
                return Ok(Hit {
                    path: FramePath(path),
                    node: hit.backend_node_id,
                });
            }
            (x, y) = inner;
        }
    }

    /// The frame that gets what the keyboard types.
    pub async fn focused_frame(&self) -> Result<FramePath, FrameError> {
        let mut frames = Arc::new(served(self.page().clone(), /*parent*/ None).await?);
        let mut path = vec![frames[0].clone()];
        let mut focus = frames[0].focus().await?;
        while focus.holder != Holder::Element {
            let around = &path.last().expect("starts at the page").document.frame;
            let mut asked = JoinSet::new();
            for child in frames.iter() {
                if child.parent.as_ref() == Some(around) {
                    let (child, frames) = (child.clone(), Arc::clone(&frames));
                    asked.spawn(async move { Ok((child.focus().await?, child, frames)) });
                }
            }
            let isolated = self.isolated_frames();
            let covered = isolated.is_some();
            for (parent, session) in isolated.unwrap_or_default() {
                if parent == *around {
                    asked.spawn(async move {
                        let focused = async {
                            let frames = served(session.clone(), Some(parent)).await?;
                            let child = frames[0].clone();
                            Ok((child.focus().await?, child, Arc::new(frames)))
                        };
                        focused
                            .await
                            .map_err(|error| FrameError::of(error, &session))
                    });
                }
            }
            match first_focused(asked).await {
                Asked::Focused(inner, child, served) => {
                    (focus, frames) = (inner, served);
                    path.push(child);
                }
                // On an element in the closed shadow root after all.
                Asked::None if focus.focused && focus.holder == Holder::Host && covered => break,
                Asked::None => return Err(FrameError::Unsettled),
                Asked::Silent(why) => return Err(why),
            }
        }
        Ok(FramePath(path))
    }
}

type FocusOf = (Focus, Frame, Arc<Vec<Frame>>);

/// Which of the frames in one document has the focus.
enum Asked {
    Focused(Focus, Frame, Arc<Vec<Frame>>),
    None,
    /// None that answered, and not all did: why.
    Silent(FrameError),
}

/// The first of `asked` to say that it has the focus, however long the others
/// take.
async fn first_focused(mut asked: JoinSet<Result<FocusOf, FrameError>>) -> Asked {
    let mut failed = None;
    let first = async {
        while let Some(answer) = asked.join_next().await {
            match answer {
                Ok(Ok((focus, frame, frames))) if focus.focused => {
                    return Some((focus, frame, frames))
                }
                Ok(Ok(_)) => {}
                // It says the most: that frame cannot answer.
                Ok(Err(crashed @ FrameError::Crashed(_))) => failed = Some(crashed),
                Ok(Err(_)) | Err(_) => failed = failed.take().or(Some(FrameError::Silent)),
            }
        }
        None
    };
    match tokio::time::timeout(FOCUS_LIMIT, first).await {
        Ok(Some((focus, frame, frames))) => Asked::Focused(focus, frame, frames),
        Ok(None) => failed.map_or(Asked::None, Asked::Silent),
        Err(_) => Asked::Silent(FrameError::Silent),
    }
}

/// How the unit square is drawn onto a quad, which is a rectangle as the
/// page's transforms draw it, perspective included: after Heckbert,
/// "Fundamentals of Texture Mapping and Image Warping", 2.2.3.
struct Projection {
    right: [f64; 3],
    down: [f64; 3],
    depth: [f64; 2],
}

impl Projection {
    fn onto(quad: &Quad) -> Self {
        let [x0, y0, x1, y1, x2, y2, x3, y3] = *quad;
        let (dx1, dx2, sx) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
        let (dy1, dy2, sy) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
        let area = dx1 * dy2 - dx2 * dy1;
        let g = (sx * dy2 - dx2 * sy) / area;
        let h = (dx1 * sy - sx * dy1) / area;
        Self {
            right: [x1 - x0 + g * x1, x3 - x0 + h * x3, x0],
            down: [y1 - y0 + g * y1, y3 - y0 + h * y3, y0],
            depth: [g, h],
        }
    }

    /// Where the point `right` and `down` in the square is drawn.
    fn at(&self, right: f64, down: f64) -> (f64, f64) {
        let ([a, b, c], [d, e, f], [g, h]) = (self.right, self.down, self.depth);
        let depth = g * right + h * down + 1.0;
        (
            (a * right + b * down + c) / depth,
            (d * right + e * down + f) / depth,
        )
    }
}

/// How far right and down in `quad` the point `(x, y)` is, each from 0 to 1
/// inside it: the inverse of [`Projection::at`]. `None` for a quad with no
/// area.
fn share(quad: &Quad, x: f64, y: f64) -> Option<(f64, f64)> {
    let Projection {
        right: [a, b, c],
        down: [d, e, f],
        depth: [g, h],
    } = Projection::onto(quad);
    let depth = (d * h - e * g) * x + (b * g - a * h) * y + (a * e - b * d);
    let right = ((e - f * h) * x + (c * h - b) * y + (b * f - c * e)) / depth;
    let down = ((f * g - d) * x + (a - c * g) * y + (c * d - a * f)) / depth;
    (right.is_finite() && down.is_finite()).then_some((right, down))
}

#[cfg(test)]
#[path = "frames_tests.rs"]
mod tests;
