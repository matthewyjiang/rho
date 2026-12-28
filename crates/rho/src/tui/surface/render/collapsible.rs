//! The Collapsibles of a column are one list: their actions form one block at
//! its right edge, whose width the actions of each item share equally.

use super::{
    block_width, buttons::EDGE, controls::Choosable, frame_inner, icon_glyph, Block, Node, Painter,
    TextRole, Theme, MAX_WIDTH,
};
use crate::tui::surface::tree::Align;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

/// Cells between two actions, and between a title and the block. The
/// keyboard's marker stands in them, so they are no fewer than its gutter.
const ROW_GAP: usize = 2;

/// Cells of the marker and the icon before a title.
const MARKS: usize = 4;

/// The widest block, which leaves titles more than half of the room beside the
/// marks on the widest surface. A row that needs more has its actions below
/// its title, so that a long label or many actions do not widen the block for
/// every item.
const WIDEST_BLOCK: usize = (frame_inner(MAX_WIDTH) - MARKS) / 2 - ROW_GAP - 1;

/// What the items of one list share.
pub(super) struct List {
    /// Cells before every item.
    pub(super) inset: usize,
    pub(super) width: usize,
    /// Cells before every title, and before what is below it.
    pub(super) indent: usize,
    /// The width of the block. `None` where it would leave titles half of the
    /// room or less: every item then has its actions below its title.
    actions_width: Option<usize>,
}

impl Painter<'_> {
    /// The list that the Collapsibles among `children` form, whatever stands
    /// between them, and the width the actions of each child need. It is as
    /// wide as the frame at the surface's own edges, and in line with the text
    /// around it elsewhere.
    pub(super) fn list<'n>(
        &self,
        children: impl ExactSizeIterator<Item = &'n Node>,
        outer: usize,
    ) -> (List, Vec<usize>) {
        let inset = if self.margin > 0 { 0 } else { self.gutter() };
        let width = (outer + self.margin).saturating_sub(inset).max(1);
        let mut indent = 0;
        let mut needs = Vec::with_capacity(children.len());
        for child in children {
            let Node::Collapsible { icon, actions, .. } = child else {
                needs.push(0);
                continue;
            };
            indent = indent.max(marks(icon.as_deref(), /*open*/ false).width());
            needs.push(self.shared_width(&shares(actions), width));
        }
        let fitting = needs.iter().copied().filter(|need| *need <= WIDEST_BLOCK);
        let widest = fitting.max().unwrap_or(0);
        let list = List {
            inset,
            width,
            indent,
            actions_width: (2 * (widest + ROW_GAP) < width.saturating_sub(indent))
                .then_some(widest),
        };
        (list, needs)
    }

    /// Draws one item, whose actions need `needed` cells for equal shares.
    pub(super) fn collapsible(&self, item: &Node, needed: usize, list: &List) -> Block {
        let (title, content) = self.collapsible_parts(item, needed, list);
        self.with_content(item, title, content)
    }

    /// `closed`, the title of `item`, above `content`, which it opened to and
    /// which comes into view with it.
    pub(super) fn with_content(
        &self,
        item: &Node,
        mut closed: Block,
        content: Option<Block>,
    ) -> Block {
        if let Some(content) = content {
            closed.append(content);
        }
        if let Node::Collapsible { focus, .. } = item {
            let rows = 0..closed.lines.len();
            for (stop, section) in &mut closed.sections {
                if stop == focus {
                    *section = rows.clone();
                }
            }
            if self.is_focused(Some(*focus)) {
                closed.focus = Some(rows);
            }
        }
        closed
    }

    /// One item's title with its actions, and what is open below it.
    pub(super) fn collapsible_parts(
        &self,
        item: &Node,
        needed: usize,
        list: &List,
    ) -> (Block, Option<Block>) {
        let painter = Painter { margin: 0, ..*self };
        let (title, content) = painter.item(item, needed, list);
        let content = content.map(|content| content.indented(list.inset));
        (title.indented(list.inset), content)
    }

    fn item(&self, item: &Node, needed: usize, list: &List) -> (Block, Option<Block>) {
        let Node::Collapsible {
            focus,
            title,
            icon,
            actions,
            content,
        } = item
        else {
            return (self.block(item, list.width), None);
        };
        let List { width, indent, .. } = *list;
        let inner = width.saturating_sub(indent).max(1);
        let shares = shares(actions);
        let beside = list
            .actions_width
            .filter(|shared| !shares.is_empty() && needed <= *shared);
        let room = beside.unwrap_or(inner);
        let in_row = if needed <= room { shares.len() } else { 1 };
        let drawn = self.shared(&shares, in_row, room);
        let gutter = self.gutter();
        let head = beside.map_or(width, |shared| width - shared - ROW_GAP);
        let title = self.title(*focus, title, head.saturating_sub(indent).max(1));
        let mut marks = marks(icon.as_deref(), content.is_some());
        marks.spans[0].style = self.heading(*focus, marks.spans[0].style);
        // Where another item has an icon, a title without one keeps its place.
        let pad = indent - marks.width();
        marks.spans.push(Span::raw(" ".repeat(pad)));
        let mut block = Block::plain(title).indented(indent);
        block.lines[0].spans.splice(..1, marks.spans);
        match beside {
            Some(shared) => {
                let cells = vec![(0, block), (width - shared - gutter, drawn)];
                block = Block::beside(cells, Align::Start);
            }
            None => block.append(drawn.indented(indent - gutter)),
        }
        // A share is too narrow for what an action's checks say.
        let mut checks = Block::default();
        for action in actions {
            checks.append_checks(self.checks(action, inner));
        }
        block.append(checks.indented(indent));
        block.sections.push((*focus, 0..block.lines.len()));
        if let Some(focus) = &mut block.focus {
            focus.end = block.lines.len();
        }
        if self.is_focused(Some(*focus)) {
            block.focus = Some(0..block.lines.len());
        }
        let content = content.as_ref().map(|content| {
            // Its gutter is the last cells of the marks.
            self.block(content, inner + gutter)
                .indented(indent - gutter)
        });
        (block, content)
    }

    /// `style`, bold and underlined under the keyboard: a title is not bold
    /// at rest, as a field's label is.
    fn heading(&self, focus: usize, style: Style) -> Style {
        if self.is_focused(Some(focus)) {
            self.label(Some(focus), style.add_modifier(Modifier::BOLD))
        } else {
            style
        }
    }

    fn title(&self, focus: usize, title: &str, width: usize) -> Vec<Line<'static>> {
        let mut lines = self.text(title, TextRole::Body, width);
        if lines.is_empty() {
            lines.push(Line::default());
        }
        let style = self.heading(focus, Theme::text());
        for span in lines.iter_mut().flat_map(|line| &mut line.spans) {
            span.style = span.style.patch(style);
        }
        lines
    }

    /// Draws `shares` in rows of `in_row` that each fill `width`, equally
    /// wide. The keyboard's gutter comes before `width`.
    fn shared(&self, shares: &[Share<'_>], in_row: usize, width: usize) -> Block {
        let mut block = Block::default();
        for row in shares.chunks(in_row.max(1)) {
            let room = width.saturating_sub(ROW_GAP * (row.len() - 1));
            let (each, left_over) = (room / row.len(), room % row.len());
            let mut x = 0;
            let mut cells = Vec::with_capacity(row.len());
            for (index, share) in row.iter().enumerate() {
                let size = each + usize::from(index < left_over);
                cells.push((x, self.share(share, /*least*/ size, size)));
                x += size + ROW_GAP;
            }
            block.append(Block::beside(cells, Align::Start));
        }
        block
    }

    /// The width that makes `shares` equally wide with room for the widest.
    /// Only options, buttons, texts, icons and placeholders are drawn to
    /// measure; anything else counts as too wide, and all of them get a row
    /// each.
    fn shared_width(&self, shares: &[Share<'_>], width: usize) -> usize {
        let widest = shares.iter().map(|share| match share {
            Share::Option(_)
            | Share::Action(
                Node::Button { .. } | Node::Text { .. } | Node::Icon(_) | Node::Placeholder(_),
            ) => {
                let drawn = self.share(share, /*least*/ 0, width);
                // An empty text draws nothing, not even the gutter.
                block_width(&drawn.lines).saturating_sub(self.gutter())
            }
            Share::Action(
                Node::Media { .. }
                | Node::Divider
                | Node::VerticalRule
                | Node::Row { .. }
                | Node::Column { .. }
                | Node::LongList(_)
                | Node::Card(_)
                | Node::Tabs { .. }
                | Node::Modal { .. }
                | Node::Collapsible { .. }
                | Node::Field { .. }
                | Node::CheckBox { .. }
                | Node::Choices { .. }
                | Node::Slider { .. },
            ) => usize::MAX,
        });
        let widest = widest.max().unwrap_or(0);
        let gaps = ROW_GAP * shares.len().saturating_sub(1);
        widest.saturating_mul(shares.len()).saturating_add(gaps)
    }

    /// One share after the keyboard's gutter, without what its checks say.
    /// Whatever is no button and no option starts where a button's label does.
    fn share(&self, share: &Share<'_>, least: usize, width: usize) -> Block {
        match share {
            Share::Option(option) => self.chip(*option, least, width),
            Share::Action(Node::Button {
                focus,
                label,
                variant,
                ..
            }) => {
                let lines = self.button(*focus, label, *variant, least, width);
                self.control(self.lead(lines, /*focus*/ None, /*at*/ 0), Some(*focus))
            }
            Share::Action(node) => {
                let outer = (width + self.gutter()).saturating_sub(EDGE);
                self.unchecked(node, outer.max(1)).indented(EDGE)
            }
        }
    }
}

/// What takes one equal share of the block.
enum Share<'a> {
    Option(Choosable<'a>),
    Action(&'a Node),
}

/// The shares of one item's `actions`. A picker with a label of its own, or
/// with its options in a list, keeps its look on a line of its own.
fn shares(actions: &[Node]) -> Vec<Share<'_>> {
    let mut shares = Vec::with_capacity(actions.len());
    for action in actions {
        match action {
            Node::Choices {
                label,
                options,
                multiple,
                chips: true,
                ..
            } if label.is_empty() => shares.extend(options.iter().map(|option| {
                Share::Option(Choosable {
                    focus: option.focus,
                    label: &option.label,
                    selected: option.selected,
                    multiple: *multiple,
                })
            })),
            Node::CheckBox {
                focus,
                label,
                checked,
                ..
            } => shares.push(Share::Option(Choosable {
                focus: *focus,
                label,
                selected: *checked,
                multiple: true,
            })),
            action => shares.push(Share::Action(action)),
        }
    }
    shares
}

/// What stands before a title: its marker, and its icon if it has one.
fn marks(icon: Option<&str>, open: bool) -> Line<'static> {
    let marker = if open { "▾ " } else { "▸ " };
    let mut marks = Line::from(Span::styled(marker, Theme::accent()));
    if let Some(name) = icon {
        let glyph = format!("{} ", icon_glyph(name));
        marks.push_span(Span::styled(glyph, Theme::accent()));
    }
    marks
}
