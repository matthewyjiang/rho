//! A tab's frames, and which of them an input goes to.
//!
//! A frame that shares the page's process answers on the tab's own session.
//! Chrome may run others in processes of their own, as it does every frame
//! from another site with site isolation on, and such a frame answers only on
//! a session of its own, which also serves the frames inside it that share its
//! process. Those sessions are [`Capture`](crate::capture::Capture)'s, which
//! attaches to each such frame before its first document. So a tab capture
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

use crate::cdp::dom::{DescribeNode, GetBoxModel, GetNodeForLocation, Quad};
use crate::cdp::page::{CreateIsolatedWorld, FrameTree, GetFrameTree};
use crate::cdp::runtime::{Evaluate, ReleaseObject, RemoteObject};
use crate::cdp::{Command, FrameId};
use crate::tab::Tab;
use crate::{CdpError, PageSession};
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
    /// as they should. What is inside them, and in the same process, is not
    /// known.
    pub silent: Vec<FrameId>,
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
/// focus. The names are the elements that can have a shadow root.
const FOCUS: &str = r##"(at) => ({
  focused: Document.prototype.hasFocus.call(document),
  holder:
    ["embed", "fencedframe", "frame", "iframe", "object"].includes(at?.localName) ? "frame"
    : at?.localName.includes("-") || ["article", "aside", "blockquote", "body", "div", "footer",
        "h1", "h2", "h3", "h4", "h5", "h6", "header", "main", "nav", "p", "section", "span"]
        .includes(at?.localName) ? "host"
    : "element",
})"##;

#[derive(Debug, Clone, Copy, Deserialize)]
struct Focus {
    focused: bool,
    holder: Holder,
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
        let world = CreateIsolatedWorld {
            frame_id: self.document.frame.clone(),
            world_name: "rho".to_owned(),
        };
        let world = self.session.call(&world).await?.execution_context_id;
        let evaluate = Evaluate {
            expression: expression.to_owned(),
            context_id: Some(world),
            return_by_value,
            await_promise: true,
            timeout: None,
        };
        // Sent in this order, so the frame is looked at after the script ran.
        let (evaluated, now) = tokio::try_join!(
            self.session.call(&evaluate),
            self.session.call(&GetFrameTree {})
        )?;
        if !shows(&now.frame_tree, &self.document) {
            return Err(unexpected("the frame shows another document".to_owned()));
        }
        match evaluated.exception_details {
            Some(thrown) => Err(unexpected(thrown.text)),
            None => Ok(evaluated.result),
        }
    }

    async fn read<T: DeserializeOwned>(&self, expression: &str) -> Result<T, CdpError> {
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

    /// Whether an element of this very document has the keyboard focus, and
    /// the frame still shows it. Costs less than [`Tab::focused_frame`], and
    /// says no when only that can tell.
    pub async fn holds_focus(&self) -> bool {
        self.focus()
            .await
            .is_ok_and(|focus| focus.focused && focus.holder == Holder::Element)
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

fn unexpected(detail: String) -> CdpError {
    CdpError::Decode {
        method: Evaluate::METHOD.to_owned(),
        detail,
    }
}

/// Whether `tree` has `document`.
fn shows(tree: &FrameTree, document: &DocumentId) -> bool {
    (tree.frame.id == document.frame && tree.frame.loader_id == document.loader)
        || tree.child_frames.iter().any(|child| shows(child, document))
}

/// The frames `session` serves, its outermost first, which is in `parent`.
async fn served(session: PageSession, parent: Option<FrameId>) -> Result<Vec<Frame>, CdpError> {
    fn add(tree: FrameTree, parent: Option<FrameId>, session: &PageSession, to: &mut Vec<Frame>) {
        let id = tree.frame.id;
        to.push(Frame {
            document: DocumentId {
                frame: id.clone(),
                loader: tree.frame.loader_id,
            },
            parent,
            url: tree.frame.url,
            session: session.clone(),
        });
        for child in tree.child_frames {
            add(child, Some(id.clone()), session, to);
        }
    }
    let tree = session.call(&GetFrameTree {}).await?.frame_tree;
    let mut frames = Vec::new();
    add(tree, parent, &session, &mut frames);
    Ok(frames)
}

fn find<'a>(frames: &'a [Frame], id: &FrameId) -> Option<&'a Frame> {
    frames.iter().find(|frame| frame.document.frame == *id)
}

impl Tab {
    /// The tab's frames. The page has as long as it takes; `limit` bounds the
    /// frames in processes of their own, all asked at once.
    pub async fn frames(&self, limit: Duration) -> Result<Frames, CdpError> {
        let mut asked = JoinSet::new();
        for (parent, session) in self.isolated_frames().unwrap_or_default() {
            asked.spawn(async move {
                let id = FrameId::from(session.target_id().as_str());
                let frames = tokio::time::timeout(limit, served(session, Some(parent))).await;
                (id, frames)
            });
        }
        let mut frames = served(self.page().clone(), None).await?;
        let mut silent = Vec::new();
        while let Some(Ok((id, answer))) = asked.join_next().await {
            match answer {
                Ok(Ok(served)) => frames.extend(served),
                // It went away meanwhile.
                Ok(Err(CdpError::Detached { .. })) => {}
                Ok(Err(_)) | Err(_) => silent.push(id),
            }
        }
        Ok(Frames { frames, silent })
    }

    /// The frame that gets a pointer at `(x, y)` of the viewport.
    pub async fn frame_at(&self, x: f64, y: f64) -> Result<FramePath, FrameError> {
        let mut path: Vec<Frame> = Vec::new();
        let mut frames = served(self.page().clone(), None).await?;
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
                return Ok(FramePath(path));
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
            frames = served(inner, Some(parent)).await?;
            view = frames[0].read(VIEW).await?;
            // In the inner frame's viewport.
            let within = |x, y| {
                share(&drawn, x, y)
                    .map(|(right, down)| (right * view.width, down * view.height))
                    .ok_or(FrameError::Unsettled)
            };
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
                return Ok(FramePath(path));
            }
            (x, y) = inner;
        }
    }

    /// The frame that gets what the keyboard types.
    pub async fn focused_frame(&self) -> Result<FramePath, FrameError> {
        let mut frames = Arc::new(served(self.page().clone(), None).await?);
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
                        let frames = served(session, Some(parent)).await?;
                        let child = frames[0].clone();
                        Ok::<_, CdpError>((child.focus().await?, child, Arc::new(frames)))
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
                Asked::Silent => return Err(FrameError::Silent),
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
    /// None that answered, and not all did.
    Silent,
}

/// The first of `asked` to say that it has the focus, however long the others
/// take.
async fn first_focused(mut asked: JoinSet<Result<FocusOf, CdpError>>) -> Asked {
    let mut failed = false;
    let first = async {
        while let Some(answer) = asked.join_next().await {
            match answer {
                Ok(Ok((focus, frame, frames))) if focus.focused => {
                    return Some((focus, frame, frames))
                }
                Ok(Ok(_)) => {}
                Ok(Err(_)) | Err(_) => failed = true,
            }
        }
        None
    };
    match tokio::time::timeout(FOCUS_LIMIT, first).await {
        Ok(Some((focus, frame, frames))) => Asked::Focused(focus, frame, frames),
        Ok(None) if !failed => Asked::None,
        Ok(None) | Err(_) => Asked::Silent,
    }
}

/// How far right and down in `quad` the point `(x, y)` is, each from 0 to 1
/// inside it. The quad is a rectangle as the page's transforms draw it, so
/// this undoes them, perspective included. `None` for a quad with no area.
fn share(quad: &Quad, x: f64, y: f64) -> Option<(f64, f64)> {
    let [x0, y0, x1, y1, x2, y2, x3, y3] = *quad;
    // The projection from the unit square, after Heckbert, "Fundamentals of
    // Texture Mapping and Image Warping", 2.2.3.
    let (dx1, dx2, sx) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
    let (dy1, dy2, sy) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
    let area = dx1 * dy2 - dx2 * dy1;
    let g = (sx * dy2 - dx2 * sy) / area;
    let h = (dx1 * sy - sx * dy1) / area;
    let (a, b, c) = (x1 - x0 + g * x1, x3 - x0 + h * x3, x0);
    let (d, e, f) = (y1 - y0 + g * y1, y3 - y0 + h * y3, y0);
    // And its inverse.
    let depth = (d * h - e * g) * x + (b * g - a * h) * y + (a * e - b * d);
    let right = ((e - f * h) * x + (c * h - b) * y + (b * f - c * e)) / depth;
    let down = ((f * g - d) * x + (a - c * g) * y + (c * d - a * f)) / depth;
    (right.is_finite() && down.is_finite()).then_some((right, down))
}

#[cfg(test)]
#[path = "frames_tests.rs"]
mod tests;
