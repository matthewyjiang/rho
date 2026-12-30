//! A page's accessibility tree as text for the model: one element per line,
//! `role "name" [ref_N]`, indented by depth.
//!
//! Only what renders is read. Chrome's accessibility tree leaves out text
//! hidden with `display: none`, `visibility: hidden` or `aria-hidden`, and
//! text it marks ignored is skipped here too, so such text does not reach
//! the model. Text hidden other ways, such as with `opacity: 0`, still does;
//! the default read keeps to the viewport, which leaves out text moved off
//! screen.
//! What a frame shows is nested under its element's line, up to a size, so
//! that no frame crowds out the page. Which frames show anything is found out
//! by [`documents`](super::documents).
//! Wrapper elements with no role or name of their own are left out and
//! their children take their place, which keeps a typical page in the
//! hundreds of lines.

mod find;

pub(super) use find::{find, unread};

use super::recipient::Site;
use super::refs::Refs;
use rho_browser::cdp::accessibility::AxNode;
use rho_browser::cdp::dom_snapshot::DocumentSnapshot;
use rho_browser::cdp::{AxNodeId, BackendNodeId};
use rho_browser::frames::DocumentId;
use std::collections::HashMap;
use std::fmt::Write as _;

/// Which elements `read_page` shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Filter {
    /// Every element in the viewport.
    Visible,
    /// Only the controls in the viewport, one per line without nesting.
    Interactive,
    /// Every element, in the viewport or not.
    All,
}

/// What a `read_page` call asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Read {
    pub(super) filter: Filter,
    /// How many levels of elements to show below the start.
    pub(super) depth: usize,
    /// The element whose subtree to show; the whole document when `None`.
    pub(super) start: Option<BackendNodeId>,
}

/// The most bytes one frame, with the frames in it, adds to a read that did
/// not start in it. On a modelled article with 22 frames, ads and forms, the
/// largest took 2,967 with every filter; one with 2,000 buttons takes 50,000.
const FRAME_BYTES: usize = 5_000;

/// The most bytes all frames together add to such a read. Those of that article
/// took 7,764; 400 small frames take 44,000.
const FRAMES_BYTES: usize = 20_000;

/// A document to read: the page's, or a frame's.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Document {
    pub(super) id: DocumentId,
    /// Root first, as `getFullAXTree` returns it. With a `view`, it may lack
    /// nodes that show nothing in there.
    pub(super) tree: Vec<AxNode>,
    /// What the viewport shows of it; [`Filter::All`] needs none.
    pub(super) view: Option<View>,
    /// Whose it is, unless the page's own site's.
    pub(super) site: Option<Site>,
    /// The frames in it, by the element that holds each.
    pub(super) frames: HashMap<BackendNodeId, Inside>,
}

impl Document {
    /// What the frame shows that `node` is the element of, if it is one.
    fn inside(&self, node: &AxNode) -> Option<&Inside> {
        self.frames.get(&node.backend_dom_node_id?)
    }

    /// How `node` shows. A frame's element keeps its line whatever its role,
    /// since what the frame shows is under it.
    fn kind(&self, node: &AxNode, start: bool) -> Kind {
        let inside = matches!(
            self.inside(node),
            Some(Inside::Document(_) | Inside::Unread(_))
        );
        Kind::of(node, start || (inside && !node.ignored))
    }
}

/// What a read has of a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Inside {
    /// The document at this index.
    Document(usize),
    /// Nothing, since a person could not see the frame, or it is outside the
    /// viewport.
    LeftOut,
    /// Nothing, for this reason.
    Unread(String),
}

/// What the viewport shows: each rendered node's box, and the scrolled
/// viewport, in document pixels.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct View {
    boxes: HashMap<BackendNodeId, Rect>,
    viewport: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
pub(super) struct Rect {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
}

impl Rect {
    /// What both cover; with no width or height when that is nothing.
    pub(super) fn common(&self, other: &Rect) -> Rect {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        Rect {
            x,
            y,
            width: (right - x).max(0.0),
            height: (bottom - y).max(0.0),
        }
    }

    fn overlaps(&self, other: &Rect) -> bool {
        self.width > 0.0
            && self.height > 0.0
            && self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
}

impl View {
    /// The view of `document` when `shown` is the part of its viewport that
    /// shows.
    pub(super) fn of(document: &DocumentSnapshot, shown: Rect) -> Self {
        let nodes = &document.nodes.backend_node_id;
        let boxes = document
            .layout
            .node_index
            .iter()
            .zip(&document.layout.bounds)
            .filter_map(|(&index, &[x, y, width, height])| {
                Some((
                    *nodes.get(index)?,
                    Rect {
                        x,
                        y,
                        width,
                        height,
                    },
                ))
            })
            .collect();
        Self {
            boxes,
            viewport: Rect {
                x: document.scroll_offset_x + shown.x,
                y: document.scroll_offset_y + shown.y,
                ..shown
            },
        }
    }

    /// Whether the viewport shows a part of `node` itself.
    fn shows(&self, node: BackendNodeId) -> bool {
        let rect = self.boxes.get(&node);
        rect.is_some_and(|rect| rect.overlaps(&self.viewport))
    }

    /// The nodes that the viewport shows a part of.
    pub(super) fn shown(&self) -> impl Iterator<Item = BackendNodeId> + '_ {
        let nodes = self.boxes.keys().copied();
        nodes.filter(|node| self.shows(*node))
    }
}

/// A rendered read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rendered {
    pub(super) text: String,
    /// Elements below the depth limit were left out.
    pub(super) cut_at_depth: bool,
    /// How many frames were left out once others had used up
    /// [`FRAMES_BYTES`], if any.
    pub(super) frames_left_out: usize,
    pub(super) unread: Unread,
}

/// What a read says that starts at an element or a frame with nothing to show.
pub(super) const NOTHING_SHOWS: &str =
    "Nothing shows here: it may be hidden, empty or outside the viewport.";

/// The frames a read could not look into.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Unread {
    /// The refs of the first few.
    named: Vec<String>,
    /// Why, for the first.
    why: String,
    count: usize,
}

impl Unread {
    fn add(&mut self, name: String, why: &str) {
        if self.count == 0 {
            why.clone_into(&mut self.why);
        }
        if self.named.len() < 3 {
            self.named.push(name);
        }
        self.count += 1;
    }

    /// A line that names them, or nothing when there are none.
    pub(super) fn note(&self) -> String {
        let named = self.named.join(", ");
        match self.count - self.named.len() {
            _ if self.count == 0 => String::new(),
            0 => format!("[Frames not read: {named} ({}).]\n", self.why),
            more => format!(
                "[Frames not read: {named} and {more} more ({}).]\n",
                self.why
            ),
        }
    }
}

impl Rendered {
    /// What the read left out, in lines that say how to read it.
    pub(super) fn notes(&self, depth: usize) -> String {
        let mut notes = String::new();
        if self.cut_at_depth {
            let _ = writeln!(
                notes,
                "[Elements deeper than depth {depth} are left out; read one with its ref.]"
            );
        }
        if self.frames_left_out > 0 {
            let _ = writeln!(
                notes,
                "[What {} more frames show is left out: all frames together add at most {FRAMES_BYTES} bytes. Read one with its ref.]",
                self.frames_left_out
            );
        }
        notes.push_str(&self.unread.note());
        notes
    }
}

/// Renders `read` of `documents[root]` and the frames in it, naming each
/// element shown with its ref in `refs`. `None` when the element `read` starts
/// at is not in the tree.
pub(super) fn render(
    documents: &[Document],
    root: usize,
    read: &Read,
    refs: &mut Refs,
) -> Option<Rendered> {
    let pages: Vec<Page<'_>> = documents.iter().map(Page::new).collect();
    let start = match read.start {
        Some(node) => *pages[root].by_dom.get(&node)?,
        None => 0,
    };
    let mut out = Out::default();
    let mut stack = vec![Step::Node(Visit {
        document: root,
        index: start,
        depth: 0,
        element_above: None,
    })];
    while let Some(step) = stack.pop() {
        let visit = match step {
            Step::Node(visit) => visit,
            Step::EndOfFrame => {
                out.end_run();
                if !out.cut_frame(&mut stack) {
                    out.close_frame(read.filter, documents, refs);
                }
                continue;
            }
        };
        let Visit {
            document,
            index,
            depth,
            element_above,
        } = visit;
        let page = &pages[document];
        let shown = &documents[document];
        let Some(node) = shown.tree.get(index) else {
            continue;
        };
        if page.in_view.as_ref().is_some_and(|in_view| !in_view[index]) {
            continue;
        }
        let is_start = document == root && index == start && read.start.is_some();
        let mut below = visit;
        match shown.kind(node, is_start) {
            Kind::Skipped => continue,
            Kind::Transparent => {}
            Kind::Text(_) if depth >= read.depth => {
                out.cut_at_depth = true;
                continue;
            }
            Kind::Text(run) => {
                // A link's or heading's text is its name, and a text
                // box's its value, already shown.
                let repeated = element_above.is_some_and(|above| {
                    let above = &shown.tree[above];
                    VALUED.contains(&role(above)) || name(above).contains(run.trim())
                });
                if read.filter != Filter::Interactive && !repeated {
                    out.text(depth, node.parent_id.as_ref(), &run);
                }
                continue;
            }
            Kind::Element if depth >= read.depth => {
                out.cut_at_depth = true;
                continue;
            }
            Kind::Element => {
                let line = Line {
                    document,
                    index,
                    indent: match read.filter {
                        Filter::Interactive => out.open.len(),
                        Filter::Visible | Filter::All => depth,
                    },
                };
                let inside = shown.inside(node);
                match inside {
                    Some(Inside::Document(inner)) => {
                        if depth + 1 >= read.depth {
                            let site = documents[*inner].site.as_ref();
                            out.element(line, site, documents, refs);
                            out.cut_at_depth = true;
                        } else if out.open_frame(line, is_start, *inner, documents, refs) {
                            stack.push(Step::EndOfFrame);
                            stack.push(Step::Node(Visit {
                                document: *inner,
                                index: 0,
                                depth: depth + 1,
                                element_above: None,
                            }));
                        }
                    }
                    Some(Inside::Unread(why)) => {
                        out.element(line, None, documents, refs);
                        if let Some(owner) = node.backend_dom_node_id {
                            out.unread.add(refs.name(&shown.id, owner), why);
                        }
                    }
                    Some(Inside::LeftOut) if is_start => {
                        out.element(line, None, documents, refs);
                        out.note(line.indent + 1, NOTHING_SHOWS);
                    }
                    Some(Inside::LeftOut) | None => {
                        if read.filter != Filter::Interactive || is_interactive(node) {
                            out.element(line, None, documents, refs);
                            below.depth += 1;
                        }
                    }
                }
                if out.cut_frame(&mut stack) || matches!(inside, Some(Inside::Document(_))) {
                    continue;
                }
                below.element_above = Some(index);
            }
        }
        for &child in page.children[index].iter().rev() {
            stack.push(Step::Node(Visit {
                index: child,
                ..below
            }));
        }
    }
    Some(out.finish())
}

enum Step {
    Node(Visit),
    /// What the frame opened last shows ends here.
    EndOfFrame,
}

/// A node to visit, and what it shows under.
#[derive(Clone, Copy)]
struct Visit {
    document: usize,
    index: usize,
    /// Its depth among the elements shown.
    depth: usize,
    /// The nearest element above it in its document.
    element_above: Option<usize>,
}

/// An element's line.
#[derive(Clone, Copy)]
struct Line {
    document: usize,
    index: usize,
    indent: usize,
}

/// The text so far, with a run of page text that has not ended yet.
#[derive(Default)]
struct Out {
    text: String,
    run: Option<Run>,
    cut_at_depth: bool,
    /// The frames the read is in, outermost first.
    open: Vec<OpenFrame>,
    /// The bytes frames added so far.
    framed: usize,
    frames_left_out: usize,
    unread: Unread,
}

/// A frame whose content is being written.
struct OpenFrame {
    line: Line,
    /// Whether the read starts at it.
    is_start: bool,
    /// Where its line starts in the text, and where its content does.
    line_at: usize,
    content_at: usize,
    /// How much it may add. None for one the read starts at, or one inside
    /// another that has a limit.
    limit: Option<usize>,
}

/// Page text that shows as one line.
struct Run {
    depth: usize,
    /// The parent of the text node that ended it.
    parent: Option<AxNodeId>,
    text: String,
}

impl Out {
    /// Adds `run`, a text node under `parent`, to the text line at `depth`,
    /// starting one if an element came between. Runs under one parent
    /// join as they are, so `<b>Hel</b>lo` stays a word; runs under
    /// different ones get a space between, so `<div>One</div><div>Two</div>`
    /// does not become one.
    fn text(&mut self, depth: usize, parent: Option<&AxNodeId>, run: &str) {
        match &mut self.run {
            Some(line) if line.depth == depth => {
                if line.parent.as_ref() != parent
                    && !line.text.ends_with(' ')
                    && !run.starts_with(' ')
                {
                    line.text.push(' ');
                }
                line.text.push_str(run);
                line.parent = parent.cloned();
            }
            _ => {
                self.end_run();
                self.run = Some(Run {
                    depth,
                    parent: parent.cloned(),
                    text: run.to_owned(),
                });
            }
        }
    }

    /// Adds an element's line, which for the element of a frame says whose
    /// `site` the frame is.
    fn element(
        &mut self,
        line: Line,
        site: Option<&Site>,
        documents: &[Document],
        refs: &mut Refs,
    ) {
        self.end_run();
        let document = &documents[line.document];
        let site = site.map(Site::of_frame).unwrap_or_default();
        let node = &document.tree[line.index];
        write_element(&mut self.text, node, line.indent, &site, &document.id, refs);
    }

    /// Adds a line of rho's own, which no text of a page looks like.
    fn note(&mut self, indent: usize, note: &str) {
        let _ = writeln!(self.text, "{:indent$}[{note}]", "", indent = indent * 2);
    }

    /// Adds the line of a frame that shows `documents[inner]`. Whether there
    /// is room for what it shows.
    fn open_frame(
        &mut self,
        line: Line,
        is_start: bool,
        inner: usize,
        documents: &[Document],
        refs: &mut Refs,
    ) -> bool {
        self.end_run();
        let limited = !is_start && self.open.iter().all(|frame| frame.limit.is_none());
        let limit = limited.then(|| FRAME_BYTES.min(FRAMES_BYTES - self.framed));
        let line_at = self.text.len();
        self.element(line, documents[inner].site.as_ref(), documents, refs);
        if limit == Some(0) {
            self.frames_left_out += 1;
            return false;
        }
        self.open.push(OpenFrame {
            line,
            is_start,
            line_at,
            content_at: self.text.len(),
            limit,
        });
        true
    }

    /// Ends the frame opened last. One that showed nothing keeps the line it
    /// would have without content.
    fn close_frame(&mut self, filter: Filter, documents: &[Document], refs: &mut Refs) {
        let Some(frame) = self.open.pop() else {
            return;
        };
        if frame.limit.is_some() {
            self.framed += self.text.len() - frame.content_at;
        }
        if self.text.len() == frame.content_at {
            if frame.is_start {
                return self.note(frame.line.indent + 1, NOTHING_SHOWS);
            }
            self.text.truncate(frame.line_at);
            let node = &documents[frame.line.document].tree[frame.line.index];
            if filter != Filter::Interactive || is_interactive(node) {
                self.element(frame.line, None, documents, refs);
            }
        }
    }

    /// Once a frame added more than it may, cuts it after the last line that
    /// fits, says so, and goes on after it in `stack`. Whether it did.
    fn cut_frame(&mut self, stack: &mut Vec<Step>) -> bool {
        let limited = self.open.iter().enumerate().find_map(|(at, frame)| {
            let end = frame.content_at + frame.limit?;
            (self.text.len() > end).then_some((at, end, frame.limit?))
        });
        let Some((at, end, limit)) = limited else {
            return false;
        };
        self.run = None;
        // A line's end is one byte, so this is a character's edge.
        let bytes = &self.text.as_bytes()[..end];
        let line_end = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        self.text.truncate(line_end.max(self.open[at].content_at));
        // `cut_frame` may run at the end of an inner frame, whose own end is
        // off the stack by then.
        let ends = stack
            .iter()
            .filter(|step| matches!(step, Step::EndOfFrame))
            .count();
        let mut left = ends.saturating_sub(at);
        while left > 0 {
            if let Some(Step::EndOfFrame) = stack.pop() {
                left -= 1;
            }
        }
        let frame = &self.open[at];
        let (indent, added) = (frame.line.indent + 1, self.text.len() - frame.content_at);
        self.framed += added;
        self.open.truncate(at);
        let which = match (limit, added) {
            (FRAME_BYTES, _) => format!("one frame adds at most {FRAME_BYTES} bytes"),
            (_, 0) => {
                self.frames_left_out += 1;
                return true;
            }
            _ => format!("all frames together add at most {FRAMES_BYTES} bytes"),
        };
        self.note(
            indent,
            &format!("Cut here: {which}. Read this frame with its ref."),
        );
        true
    }

    fn end_run(&mut self) {
        if let Some(Run { depth, text, .. }) = self.run.take() {
            let run = text.trim();
            if !run.is_empty() {
                let _ = writeln!(
                    self.text,
                    "{:indent$}text {}",
                    "",
                    quoted(run),
                    indent = depth * 2
                );
            }
        }
    }

    fn finish(mut self) -> Rendered {
        self.end_run();
        Rendered {
            text: self.text,
            cut_at_depth: self.cut_at_depth,
            frames_left_out: self.frames_left_out,
            unread: self.unread,
        }
    }
}

/// A document's nodes by position, with each one's children.
struct Page<'a> {
    tree: &'a [AxNode],
    children: Vec<Vec<usize>>,
    by_dom: HashMap<BackendNodeId, usize>,
    /// Whether each node shows in the viewport; `None` when all are read.
    in_view: Option<Vec<bool>>,
}

impl<'a> Page<'a> {
    fn new(document: &'a Document) -> Self {
        let tree = document.tree.as_slice();
        let by_id: HashMap<&AxNodeId, usize> = tree
            .iter()
            .enumerate()
            .map(|(index, node)| (&node.node_id, index))
            .collect();
        let children = tree
            .iter()
            .map(|node| {
                node.child_ids
                    .iter()
                    .filter_map(|child| by_id.get(child).copied())
                    .collect()
            })
            .collect();
        let by_dom = tree
            .iter()
            .enumerate()
            .filter_map(|(index, node)| Some((node.backend_dom_node_id?, index)))
            .collect();
        let mut page = Self {
            tree,
            children,
            by_dom,
            in_view: None,
        };
        page.in_view = document.view.as_ref().map(|view| page.in_view(view));
        page
    }

    /// Every node reachable from the root, parents before children and
    /// siblings in page order.
    fn document_order(&self) -> Vec<usize> {
        let mut order = Vec::with_capacity(self.tree.len());
        let mut seen = vec![false; self.tree.len()];
        let mut stack = if self.tree.is_empty() {
            Vec::new()
        } else {
            vec![0]
        };
        while let Some(index) = stack.pop() {
            if std::mem::replace(&mut seen[index], true) {
                continue;
            }
            order.push(index);
            stack.extend(self.children[index].iter().rev());
        }
        order
    }

    /// Whether each node, or any node below it, has a box in the viewport.
    fn in_view(&self, view: &View) -> Vec<bool> {
        let mut in_view: Vec<bool> = self
            .tree
            .iter()
            .map(|node| node.backend_dom_node_id.is_some_and(|dom| view.shows(dom)))
            .collect();
        for &index in self.document_order().iter().rev() {
            if self.children[index].iter().any(|&child| in_view[child]) {
                in_view[index] = true;
            }
        }
        in_view
    }
}

/// How a node shows.
enum Kind {
    /// Not at all, nor anything below it.
    Skipped,
    /// Not itself; its children show in its place.
    Transparent,
    /// As text joined into its line.
    Text(String),
    /// As an element line.
    Element,
}

impl Kind {
    fn of(node: &AxNode, start: bool) -> Self {
        let role = role(node);
        match role {
            // Line boxes of a text run, which repeat its text.
            "InlineTextBox" => Self::Skipped,
            "StaticText" if node.ignored => Self::Skipped,
            "StaticText" => Self::Text(clean(
                node.name
                    .as_ref()
                    .and_then(|name| name.as_str())
                    .unwrap_or(""),
            )),
            _ if start => Self::Element,
            _ if node.ignored => Self::Transparent,
            "RootWebArea" | "WebArea" => Self::Transparent,
            "generic" | "none" | "" if !has_name(node) => Self::Transparent,
            _ => Self::Element,
        }
    }
}

fn role(node: &AxNode) -> &str {
    node.role
        .as_ref()
        .and_then(|role| role.as_str())
        .unwrap_or("")
}

fn name(node: &AxNode) -> String {
    clean(
        node.name
            .as_ref()
            .and_then(|name| name.as_str())
            .unwrap_or(""),
    )
}

fn has_name(node: &AxNode) -> bool {
    !name(node).trim().is_empty()
}

/// The roles a person acts on.
const INTERACTIVE: [&str; 17] = [
    "button",
    "checkbox",
    "combobox",
    "link",
    "listbox",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "radio",
    "searchbox",
    "slider",
    "spinbutton",
    "switch",
    "tab",
    "textbox",
    "treeitem",
];

fn is_interactive(node: &AxNode) -> bool {
    INTERACTIVE.contains(&role(node))
        || (has_name(node) && property(node, "focusable") == Some(&serde_json::Value::Bool(true)))
}

fn property<'a>(node: &'a AxNode, name: &str) -> Option<&'a serde_json::Value> {
    node.properties
        .iter()
        .find(|property| property.name == name)
        .and_then(|property| property.value.value.as_ref())
}

/// The roles whose value is what a person typed or picked.
const VALUED: [&str; 5] = ["textbox", "searchbox", "combobox", "spinbutton", "slider"];

/// Writes the line of `node` of `document`; `site` says whose frame it is or
/// is in.
fn write_element(
    text: &mut String,
    node: &AxNode,
    indent: usize,
    site: &str,
    document: &DocumentId,
    refs: &mut Refs,
) {
    use serde_json::Value;

    let role = role(node);
    let _ = write!(text, "{:indent$}{role}", "", indent = indent * 2);
    let name = name(node);
    if !name.trim().is_empty() {
        let _ = write!(text, " {}", quoted(name.trim()));
    }
    if VALUED.contains(&role) {
        if let Some(value) = node.value.as_ref().and_then(|value| value.value.as_ref()) {
            let value = match value {
                Value::String(value) => clean(value),
                other => other.to_string(),
            };
            let _ = write!(text, " value={}", quoted(&value));
        }
    }
    if let Some(Value::Number(level)) = property(node, "level") {
        let _ = write!(text, " level={level}");
    }
    match property(node, "checked") {
        Some(Value::String(checked)) if checked == "true" => text.push_str(" checked"),
        Some(Value::String(checked)) if checked == "mixed" => text.push_str(" mixed"),
        Some(Value::Bool(true)) => text.push_str(" checked"),
        _ => {}
    }
    match property(node, "expanded") {
        Some(Value::Bool(true)) => text.push_str(" expanded"),
        Some(Value::Bool(false)) => text.push_str(" collapsed"),
        _ => {}
    }
    for state in ["selected", "disabled"] {
        if property(node, state) == Some(&Value::Bool(true)) {
            let _ = write!(text, " {state}");
        }
    }
    text.push_str(site);
    if let Some(dom) = node.backend_dom_node_id {
        let _ = write!(text, " [{}]", refs.name(document, dom));
    }
    text.push('\n');
}

/// `text` with each run of whitespace one space, kept at the ends so runs
/// still join with their spaces, and control characters gone, so page
/// text cannot break a line or fake one.
fn clean(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = true;
        } else if !c.is_control() {
            if std::mem::take(&mut space) {
                cleaned.push(' ');
            }
            cleaned.push(c);
        }
    }
    if space {
        cleaned.push(' ');
    }
    cleaned
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
