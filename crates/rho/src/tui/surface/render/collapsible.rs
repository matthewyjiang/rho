//! The Collapsibles of a column are one list: their actions form one block at
//! its right edge, whose width the actions of each item share equally.

use super::{
    block_width, buttons::EDGE, frame_inner, icon_glyph, Block, Node, Painter, Theme, MAX_WIDTH,
    ROW_GAP,
};
use crate::tui::markdown::{
    push_wrapped_markdown_without_copy_button, CodeFenceState, StreamLineStart,
};
use ratatui::text::{Line, Span};

/// Cells of the marker and the icon before a title.
const MARKS: usize = 4;

/// The widest block, which leaves titles more than half of the room beside the
/// marks on the widest surface. A row that needs more has its actions below
/// its title, so that a long label or many actions do not widen the block for
/// every item.
const WIDEST_BLOCK: usize = (frame_inner(MAX_WIDTH) - MARKS) / 2 - ROW_GAP - 1;

/// What the items of one list share.
pub(super) struct List {
    width: usize,
    /// Cells before every title, and before what is below it.
    indent: usize,
    /// The width of the block. `None` where it would leave titles half of the
    /// room or less: every item then has its actions below its title.
    actions_width: Option<usize>,
}

impl Painter<'_> {
    /// The list that the Collapsibles among `children` form, whatever stands
    /// between them, and the width the actions of each child need.
    pub(super) fn list(&self, children: &[Node], width: usize) -> (List, Vec<usize>) {
        let mut indent = 0;
        let mut needs = Vec::with_capacity(children.len());
        for child in children {
            let Node::Collapsible { icon, actions, .. } = child else {
                needs.push(0);
                continue;
            };
            indent = indent.max(marks(icon.as_deref(), /*open*/ false).width());
            needs.push(self.shared_width(actions, width));
        }
        let fitting = needs.iter().copied().filter(|need| *need <= WIDEST_BLOCK);
        let widest = fitting.max().unwrap_or(0);
        let list = List {
            width,
            indent,
            actions_width: (2 * (widest + ROW_GAP) < width.saturating_sub(indent))
                .then_some(widest),
        };
        (list, needs)
    }

    /// Draws one item, whose actions need `needed` cells for equal shares.
    pub(super) fn collapsible(&self, item: &Node, needed: usize, list: &List) -> Block {
        let Node::Collapsible {
            focus,
            title,
            icon,
            actions,
            content,
        } = item
        else {
            return self.block(item, list.width);
        };
        let List { width, indent, .. } = *list;
        let inner = width.saturating_sub(indent).max(1);
        let beside = list
            .actions_width
            .filter(|shared| !actions.is_empty() && needed <= *shared);
        let room = beside.unwrap_or(inner);
        let in_row = if needed <= room { actions.len() } else { 1 };
        let drawn = self.shared(actions, in_row, room);
        let head = beside.map_or(width, |shared| width - shared - ROW_GAP);
        let title = self.title(Some(*focus), title, head.saturating_sub(indent).max(1));
        let mut marks = marks(icon.as_deref(), content.is_some());
        marks.spans[0].style = self.label(Some(*focus), marks.spans[0].style);
        // Where another item has an icon, a title without one keeps its place.
        let pad = indent - marks.width();
        marks.spans.push(Span::raw(" ".repeat(pad)));
        let mut block = Block::plain(title).indented(indent);
        block.lines[0].spans.splice(..1, marks.spans);
        match beside {
            Some(shared) => block = Block::beside(vec![(head, block), (shared, drawn)]),
            None => block.append(drawn.indented(indent)),
        }
        // A share is too narrow for what an action's checks say.
        let mut checks = Block::default();
        for action in actions {
            checks.push_failures(action.failures(), inner);
        }
        block.append(checks.indented(indent));
        if let Some(focus) = &mut block.focus {
            focus.end = block.lines.len();
        }
        if let Some(content) = content {
            block.append(self.block(content, inner).indented(indent));
        }
        if self.is_focused(Some(*focus)) {
            block.focus = Some(0..block.lines.len());
        }
        block
    }

    fn title(&self, focus: Option<usize>, title: &str, width: usize) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        push_wrapped_markdown_without_copy_button(
            &mut lines,
            title,
            width,
            &mut CodeFenceState::default(),
            StreamLineStart::Fresh,
        );
        if lines.is_empty() {
            lines.push(Line::default());
        }
        let style = self.label(focus, Theme::text());
        for span in lines.iter_mut().flat_map(|line| &mut line.spans) {
            span.style = span.style.patch(style);
        }
        lines
    }

    /// Draws `actions` in rows of `in_row` that each fill `width`, with an
    /// equal share for each action.
    fn shared(&self, actions: &[Node], in_row: usize, width: usize) -> Block {
        let mut block = Block::default();
        for row in actions.chunks(in_row.max(1)) {
            let room = width.saturating_sub(ROW_GAP * (row.len() - 1));
            let (share, left_over) = (room / row.len(), room % row.len());
            let cells = row.iter().enumerate().map(|(index, action)| {
                let size = share + usize::from(index < left_over);
                (size, self.action(action, /*least*/ size, size))
            });
            block.append(Block::beside(cells.collect()));
        }
        block
    }

    /// The width that gives each of `actions` an equal share with room for
    /// the widest. Only buttons, texts, icons, checkboxes and placeholders are
    /// drawn to measure; anything else counts as too wide, and all of them get
    /// a row each.
    fn shared_width(&self, actions: &[Node], width: usize) -> usize {
        let widest = actions.iter().map(|action| match action {
            Node::Button { .. }
            | Node::Text { .. }
            | Node::Icon(_)
            | Node::CheckBox { .. }
            | Node::Placeholder(_) => block_width(&self.action(action, /*least*/ 0, width).lines),
            Node::Media { .. }
            | Node::Divider
            | Node::Row(_)
            | Node::Column(_)
            | Node::Card(_)
            | Node::Tabs { .. }
            | Node::Modal { .. }
            | Node::Collapsible { .. }
            | Node::Field { .. }
            | Node::Choices { .. }
            | Node::Slider { .. }
            | Node::List { .. }
            | Node::Facts(_) => usize::MAX,
        });
        let widest = widest.max().unwrap_or(0);
        let gaps = ROW_GAP * actions.len().saturating_sub(1);
        widest.saturating_mul(actions.len()).saturating_add(gaps)
    }

    /// One action, without what its checks say. Whatever is no button
    /// starts where a button's label does.
    fn action(&self, node: &Node, least: usize, width: usize) -> Block {
        match node {
            Node::Button {
                focus,
                label,
                variant,
                ..
            } => self.control(
                self.button(*focus, label, *variant, least, width),
                Some(*focus),
            ),
            node => self
                .unchecked(node, width.saturating_sub(EDGE).max(1))
                .indented(EDGE),
        }
    }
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
