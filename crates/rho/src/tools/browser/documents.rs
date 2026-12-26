//! Gathers what a read needs of the documents a tab shows: the page's and its
//! frames'.
//!
//! What a frame shows is left out when a person could not see it: when its
//! element is hidden, transparent, tiny or off the page, and for a read of the
//! viewport, when nothing of it is in there. Its element's line stays.
//!
//! Calls go out together, in rounds: the frames, where each is, and what
//! each shows. A frame that fails or is slow costs only itself, or in a read of
//! the viewport, also those that its session serves.
//!
//! For a read of the viewport, only what shows is asked for, see [`in_view`].
//! The whole trees are read where that would not save time.

mod in_view;

use super::recipient::Site;
use super::refs::Element;
use super::snapshot::{Document, Filter, Inside, Rect, View};
use super::tabs::{answer, execution, OpenTab};
use crate::browser::VIEWPORT;
use futures_util::future::join_all;
use rho_browser::cdp::accessibility::{AxNode, AxTree, GetFullAxTree};
use rho_browser::cdp::dom_snapshot::CaptureSnapshot;
use rho_browser::cdp::{BackendNodeId, FrameId};
use rho_browser::frames::{DocumentId, Frame};
use rho_browser::CdpError;
use rho_sdk::tool::ToolError;
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;

/// How long a frame has for each round of calls. Those that read only what shows
/// are one round, shared by the frames of a session, and reading the whole trees
/// instead is another. The trees of 34 frames took 8 ms together and one of
/// 2,000 buttons 107, but one of 20,000 took 2.5 to 4.2 s (chrome-headless-shell
/// 158, Linux).
pub(super) const ANSWER_LIMIT: Duration = Duration::from_secs(2);

/// How many pixels of a frame must show, each way. Any limit from 2 to 18 told
/// the same frames apart on a page with 25 ads, trackers and forms.
const SMALLEST: f64 = 10.0;

/// `parent(element)`: the element around one as it is drawn, through slots and
/// shadow roots. Taken from the prototypes, since `<input name=parentNode>`
/// hides its form's.
const PARENT: &str = r##"const parent = (() => {
  const getter = (type, name) => Object.getOwnPropertyDescriptor(type.prototype, name).get;
  const slot = getter(Element, "assignedSlot");
  const node = getter(Node, "parentNode");
  return (element) => {
    const at = slot.call(element) ?? node.call(element);
    if (at instanceof ShadowRoot) return at.host;
    return at instanceof Element ? at : null;
  };
})();"##;

/// `function`, which may use [`PARENT`].
pub(super) fn with_parent(function: &str) -> String {
    format!("function (...given) {{ {PARENT} return ({function}).apply(this, given); }}")
}

/// Where the element of a frame is in the document around it, in that
/// document's viewport. Ancestors that clip it are walked, since an
/// `IntersectionObserver` never answers in a document that is not drawn. Runs
/// after [`PARENT`].
const PLACE: &str = r##"function () {
  const box = this.getBoundingClientRect();
  let { left, top, right, bottom } = box;
  const own = getComputedStyle(this);
  let position = own.position;
  let clear = own.opacity !== "0";
  // From the prototypes, as in PARENT.
  const read = (type, name, of) => Object.getOwnPropertyDescriptor(type.prototype, name).get.call(of);
  // Its far corner once all around it is scrolled back as far as it goes.
  let [far_right, far_bottom] = [box.right, box.bottom];
  const scroll_back = (at, x, y, width, height) => {
    // Some count from their end, down to negative offsets.
    const back = (offset, range, reversed) => reversed || offset < 0 ? Math.max(0, range + offset) : offset;
    const { direction, flexDirection } = getComputedStyle(at);
    far_right += back(x, read(Element, "scrollWidth", at) - width, (direction === "rtl") !== (flexDirection === "row-reverse"));
    far_bottom += back(y, read(Element, "scrollHeight", at) - height, flexDirection === "column-reverse");
  };
  // An open dialog or popover is drawn over the page, whatever is around it.
  const above = (at) => Element.prototype.matches.call(at, ":modal, :popover-open") ? null : parent(at);
  for (let at = above(this); at; at = above(at)) {
    const style = getComputedStyle(at);
    clear &&= style.opacity !== "0";
    const holds = style.transform !== "none"
      || (position !== "fixed" && (position !== "absolute" || style.position !== "static"));
    if (!holds || at instanceof HTMLHtmlElement) continue;
    // Without a doctype, the body gives the window's offsets.
    if (at !== read(Document, "scrollingElement", document) && style.overflow !== "visible") {
      scroll_back(at, ...["scrollLeft", "scrollTop", "clientWidth", "clientHeight"].map((name) => read(Element, name, at)));
    }
    // The viewport takes the body's overflow, and these displays have none.
    const clips = !(at instanceof HTMLBodyElement) && !["inline", "contents"].includes(style.display);
    if (clips && style.overflow !== "visible") {
      const clip = Element.prototype.getBoundingClientRect.call(at);
      left = Math.max(left, clip.left);
      top = Math.max(top, clip.top);
      right = Math.min(right, clip.right);
      bottom = Math.min(bottom, clip.bottom);
    }
    position = style.position;
  }
  if (position !== "fixed") {
    scroll_back(read(Document, "documentElement", document), scrollX, scrollY, innerWidth, innerHeight);
  }
  const across = box.width / (this.offsetWidth || 1);
  const down = box.height / (this.offsetHeight || 1);
  return {
    rendered: clear && this.checkVisibility({ visibilityProperty: true })
      && far_right > 0 && far_bottom > 0,
    width: box.width,
    height: box.height,
    clipped: { x: left, y: top, width: right - left, height: bottom - top },
    left: box.left + (this.clientLeft + parseFloat(own.paddingLeft)) * across,
    top: box.top + (this.clientTop + parseFloat(own.paddingTop)) * down,
    across,
    down,
  };
}"##;

#[derive(Debug, Deserialize)]
struct Place {
    /// Not hidden, transparent, or where no scrolling reaches.
    rendered: bool,
    width: f64,
    height: f64,
    /// What its ancestors leave of it.
    clipped: Rect,
    /// Where the frame's own viewport starts.
    left: f64,
    top: f64,
    /// How much larger than its own pixels the frame is drawn.
    across: f64,
    down: f64,
}

impl Place {
    /// Whether a person could see it, perhaps after scrolling.
    fn can_show(&self) -> bool {
        self.rendered && self.width >= SMALLEST && self.height >= SMALLEST
    }

    /// The part of the frame's own viewport that shows when `around` is the
    /// part that shows of the one around it.
    fn shown(&self, around: Rect) -> Option<Rect> {
        let shown = self.clipped.common(&around);
        (shown.width >= SMALLEST && shown.height >= SMALLEST).then_some(Rect {
            x: (shown.x - self.left) / self.across,
            y: (shown.y - self.top) / self.down,
            width: shown.width / self.across,
            height: shown.height / self.down,
        })
    }
}

/// The page and the frames of a tab that show something.
struct Layout {
    /// The page first, and each frame after the one around it.
    shown: Vec<Shown>,
    /// Why, for the documents that could not be asked.
    unread: HashMap<DocumentId, String>,
    missing: Missing,
}

/// What a read knows of frames it cannot even name.
#[derive(Debug, Clone, Copy)]
pub(super) struct Missing {
    /// How many are in an element that could not be found in time.
    unplaced: usize,
    /// Whether frames in processes of their own are known.
    isolated_known: bool,
}

impl Missing {
    pub(super) fn note(self) -> String {
        let mut note = String::new();
        if self.unplaced > 0 {
            note = format!(
                "[{} frames may be missing here: the page did not say in time where they are. Read it again.]\n",
                self.unplaced
            );
        }
        if !self.isolated_known {
            note.push_str("[Frames from other sites may be missing here: rho could not follow this tab's frames. Open the page in a new tab to try again.]\n");
        }
        note
    }
}

struct Shown {
    frame: Frame,
    /// The part of its viewport that shows.
    view: Rect,
    site: Option<Site>,
    /// The document around it, by its index, and the element there.
    owner: Option<(usize, BackendNodeId)>,
    frames: HashMap<BackendNodeId, Inside>,
}

/// The documents a tab shows.
pub(super) struct Documents {
    /// The page's address.
    pub(super) url: String,
    /// The page's first. One that could not be read has no nodes.
    pub(super) all: Vec<Document>,
    /// Why, for the documents that could not be read.
    pub(super) unread: HashMap<DocumentId, String>,
    pub(super) missing: Missing,
}

/// `call`, about a frame, or why it failed.
async fn soon<T, E: std::fmt::Display>(
    call: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, String> {
    match tokio::time::timeout(ANSWER_LIMIT, call).await {
        Ok(answer) => answer.map_err(|error| error.to_string()),
        Err(_) => Err(format!(
            "it did not answer within {} s",
            ANSWER_LIMIT.as_secs()
        )),
    }
}

fn failed(error: String) -> ToolError {
    execution(format!("the browser could not read the page: {error}"))
}

async fn layout(open: &OpenTab, filter: Filter) -> Result<Layout, ToolError> {
    let listed = answer(open.tab().frames(ANSWER_LIMIT))
        .await
        .map_err(failed)?;
    let page = &listed.frames[0];
    let around = |id: &FrameId| listed.frames.iter().find(|it| it.document.frame == *id);
    // Each frame's place, by the frame around it.
    let inner = listed.frames.iter().filter_map(|frame| {
        let parent = around(frame.parent.as_ref()?)?;
        Some((parent, &frame.document.frame, Ok(frame)))
    });
    let silent = listed.silent.iter().filter_map(|silent| {
        let why = match &silent.crash {
            Some(crash) => format!("{crash}; reload the page to bring it back"),
            None => "it did not answer as it should".to_owned(),
        };
        Some((around(&silent.parent)?, &silent.frame, Err(why)))
    });
    let script = &with_parent(PLACE);
    let page_origin = &answer(page.origin()).await.map_err(failed)?;
    let listed = &listed;
    let places = join_all(inner.chain(silent).map(|(parent, id, frame)| async move {
        let owner = match tokio::time::timeout(ANSWER_LIMIT, parent.owner_of(id)).await {
            Ok(Ok(owner)) => owner,
            // It is gone.
            Ok(Err(CdpError::Protocol { .. } | CdpError::Detached { .. })) => return None,
            Ok(Err(_)) | Err(_) => return Some(None),
        };
        let place = async {
            let place = soon(parent.call_on(owner, script, Vec::new())).await?;
            serde_json::from_value::<Place>(place).map_err(|error| error.to_string())
        };
        let site = async {
            let frame = frame.clone()?;
            let path = listed.path(&frame.document).ok_or("it is gone")?;
            soon(Site::of(&path, page_origin)).await
        };
        let (place, site) = tokio::join!(place, site);
        Some(Some((&parent.document.frame, (owner, frame, place, site))))
    }))
    .await;
    let mut inside: HashMap<&FrameId, Vec<_>> = HashMap::new();
    let mut unplaced = 0;
    for place in places.into_iter().flatten() {
        match place {
            Some((parent, frame)) => inside.entry(parent).or_default().push(frame),
            None => unplaced += 1,
        }
    }

    let mut shown = vec![Shown {
        frame: page.clone(),
        view: Rect {
            x: 0.0,
            y: 0.0,
            width: f64::from(VIEWPORT.width),
            height: f64::from(VIEWPORT.height),
        },
        site: None,
        owner: None,
        frames: HashMap::new(),
    }];
    let mut unread = HashMap::new();
    let mut at = 0;
    while at < shown.len() {
        let id = shown[at].frame.document.frame.clone();
        for (owner, frame, place, site) in inside.remove(&id).unwrap_or_default() {
            let view = match (&place, filter) {
                (Ok(place), _) if !place.can_show() => Err(Inside::LeftOut),
                (Ok(place), Filter::Visible | Filter::Interactive) => {
                    place.shown(shown[at].view).ok_or(Inside::LeftOut)
                }
                (Ok(place), Filter::All) => Ok(place.clipped),
                (Err(why), _) => Err(Inside::Unread(why.clone())),
            };
            let read = view.and_then(|view| {
                let site = site.map_err(Inside::Unread)?;
                let frame = frame.clone().map_err(Inside::Unread)?;
                Ok(Shown {
                    frame: frame.clone(),
                    view,
                    site,
                    owner: Some((at, owner)),
                    frames: HashMap::new(),
                })
            });
            let inside = match read {
                Ok(frame) => {
                    shown.push(frame);
                    Inside::Document(shown.len() - 1)
                }
                Err(inside) => {
                    if let (Ok(frame), Inside::Unread(why)) = (frame, &inside) {
                        unread.insert(frame.document.clone(), why.clone());
                    }
                    inside
                }
            };
            shown[at].frames.insert(owner, inside);
        }
        at += 1;
    }
    Ok(Layout {
        shown,
        unread,
        missing: Missing {
            unplaced,
            isolated_known: listed.isolated_known,
        },
    })
}

/// How many frames of the tab show something, or might, and which are missing
/// from that count.
pub(super) async fn count_frames(open: &OpenTab) -> Result<(usize, Missing), ToolError> {
    let layout = layout(open, Filter::All).await?;
    let frames = layout.shown.iter().flat_map(|shown| shown.frames.values());
    let count = frames
        .filter(|inside| matches!(inside, Inside::Document(_) | Inside::Unread(_)))
        .count();
    Ok((count, layout.missing))
}

/// The documents `open` shows, for a read with `filter`, with the element
/// `start` in it if the page still has it. The tab's refs follow its page.
pub(super) async fn gather(
    open: &mut OpenTab,
    filter: Filter,
    start: Option<&Element>,
) -> Result<Documents, ToolError> {
    let Layout {
        shown,
        mut unread,
        missing,
    } = layout(open, filter).await?;
    open.refs.follow(&shown[0].frame.document);

    // By session, the page's first, which serves the first of `shown`.
    let mut sessions: Vec<Vec<usize>> = Vec::new();
    let session = |index: usize| shown[index].frame.session().session_id();
    for index in 0..shown.len() {
        let known = |it: &&mut Vec<usize>| session(it[0]) == session(index);
        match sessions.iter_mut().find(known) {
            Some(indexes) => indexes.push(index),
            None => sessions.push(vec![index]),
        }
    }
    let page = &shown[0].frame;
    // Sent after the page's tree, so the address is that of the page the tree is
    // of.
    let now = async { tokio::join!(open.url(), open.tab().page_frame()) };
    // One limit for all of it, as what is asked after a slow answer waits too.
    let page_read = answer(async {
        let read = read_session(&shown, &sessions[0], filter, start, now);
        let (trees, (url, now)) = read.await;
        now.map(|now| (trees, url, now))
    });
    let others = join_all(sessions[1..].iter().map(|indexes| async {
        let nothing = std::future::ready(());
        read_session(&shown, indexes, filter, start, nothing)
            .await
            .0
    }));
    let (page_read, others) = tokio::join!(page_read, others);
    let (page_trees, url, now) = page_read.map_err(failed)?;
    if now.document != page.document {
        return Err(failed("it navigated meanwhile. Read it again".to_owned()));
    }
    let trees = std::iter::once(page_trees).chain(others).flatten();
    let mut trees: Vec<(usize, Tree)> = sessions.into_iter().flatten().zip(trees).collect();
    trees.sort_by_key(|(index, _)| *index);
    // A frame that navigated meanwhile may have been read under the name of
    // the site it showed before.
    let still = answer(open.tab().frames(ANSWER_LIMIT)).await;

    let mut all: Vec<Document> = Vec::with_capacity(shown.len());
    for (shown, (index, tree)) in shown.into_iter().zip(trees) {
        let id = shown.frame.document.clone();
        let read = tree.and_then(|tree| {
            if index > 0 {
                let still = still.as_ref().map_err(String::clone)?;
                if !still.frames.iter().any(|frame| frame.document == id) {
                    return Err("it changed meanwhile".to_owned());
                }
            }
            Ok(tree)
        });
        let (tree, view) = match (read, shown.owner) {
            (Ok(read), _) => read,
            (Err(why), None) => return Err(failed(why)),
            (Err(why), Some((around, owner))) => {
                all[around]
                    .frames
                    .insert(owner, Inside::Unread(why.clone()));
                unread.insert(id.clone(), why);
                (Vec::new(), None)
            }
        };
        all.push(Document {
            id,
            tree,
            view,
            site: shown.site,
            frames: shown.frames,
        });
    }
    Ok(Documents {
        url,
        all,
        unread,
        missing,
    })
}

/// A document's tree, and what the viewport shows of it, which a read of the
/// whole document does not need; or why it could not be read.
type Tree = Result<(Vec<AxNode>, Option<View>), String>;

/// Reads the documents of `shown` at `indexes`, which one session serves, in
/// that order. Also waits for `then`, which is sent once the parts in view were
/// read, or for whole trees, after the first and before the others.
async fn read_session<T>(
    shown: &[Shown],
    indexes: &[usize],
    filter: Filter,
    start: Option<&Element>,
    then: impl std::future::Future<Output = T>,
) -> (Vec<Tree>, T) {
    let session = shown[indexes[0]].frame.session();
    match filter {
        Filter::Visible | Filter::Interactive => {}
        Filter::All => return whole_trees(shown, indexes, filter, then).await,
    }
    let wanted: Vec<_> = indexes
        .iter()
        .map(|&index| {
            let Shown { frame, view, .. } = &shown[index];
            let start = start.filter(|it| it.document == frame.document);
            in_view::Wanted {
                frame: &frame.document.frame,
                shown: *view,
                start: start.map(|it| it.node),
            }
        })
        .collect();
    let trees = match within(indexes[0], in_view::read(session, &wanted)).await {
        Ok(Some(parts)) => {
            let parts = parts.into_iter();
            parts.map(|it| Ok((it.tree, Some(it.view)))).collect()
        }
        Ok(None) => return whole_trees(shown, indexes, filter, then).await,
        Err(why) => indexes.iter().map(|_| Err(why.clone())).collect(),
    };
    (trees, then.await)
}

/// The whole trees of the documents of `shown` at `indexes`, with what the
/// viewport shows of each for a `filter` that needs it, and the answer to
/// `then`.
async fn whole_trees<T>(
    shown: &[Shown],
    indexes: &[usize],
    filter: Filter,
    then: impl std::future::Future<Output = T>,
) -> (Vec<Tree>, T) {
    let snapshot = async {
        match filter {
            Filter::Visible | Filter::Interactive => {
                let session = shown[indexes[0]].frame.session();
                let capture = CaptureSnapshot::default();
                within(indexes[0], session.call(&capture)).await.map(Some)
            }
            Filter::All => Ok(None),
        }
    };
    let tree = |&index: &usize| within(index, tree_of(&shown[index].frame));
    // Sent in this order. A slow frame holds up what is asked after it, even
    // once rho no longer waits for it, so the frames come last.
    let (snapshot, first, then, others) = tokio::join!(
        snapshot,
        tree(&indexes[0]),
        then,
        join_all(indexes[1..].iter().map(tree))
    );
    let trees = std::iter::once(first).chain(others);
    let views = indexes.iter().zip(trees).map(|(&index, tree)| {
        let tree = tree?;
        let Some(snapshot) = snapshot.as_ref().map_err(String::clone)? else {
            return Ok((tree.nodes, None));
        };
        let root = tree.nodes.first().and_then(|node| node.backend_dom_node_id);
        let mut documents = snapshot.documents.iter();
        let document = documents
            .find(|it| it.nodes.backend_node_id.first().copied() == root)
            .ok_or("it changed meanwhile")?;
        Ok((tree.nodes, Some(View::of(document, shown[index].view))))
    });
    (views.collect(), then)
}

/// `call`, about the document at `index`, or why it failed. The page, which is
/// the first, has longer than a frame.
async fn within<T, E: std::fmt::Display>(
    index: usize,
    call: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, String> {
    match index {
        0 => answer(call).await,
        _ => soon(call).await,
    }
}

async fn tree_of(frame: &Frame) -> Result<AxTree, CdpError> {
    let tree = GetFullAxTree {
        depth: None,
        frame_id: Some(frame.document.frame.clone()),
    };
    frame.session().call(&tree).await
}

// Site isolation is turned on by a shell script around the browser.
#[cfg(all(test, unix))]
#[path = "documents_live_tests.rs"]
mod live_tests;
