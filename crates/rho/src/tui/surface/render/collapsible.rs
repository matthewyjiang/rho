//! Neighbouring Collapsibles are a list: their actions line up in columns,
//! the first ones, the second ones, and so on.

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

/// The widest action that takes a column: a quarter of the room beside the
/// marks on the widest surface. One long label would widen the column of
/// every neighbour.
const WIDEST_ACTION: usize = (frame_inner(MAX_WIDTH) - MARKS) / 4;

/// What the items of one list share.
struct List {
    width: usize,
    /// Cells before every title, and before what is below it.
    indent: usize,
    columns: Vec<usize>,
    /// Whether the columns leave titles more than half of the room. If not,
    /// every item has its actions below its title.
    beside: bool,
}

impl Painter<'_> {
    /// Draws `items`, all Collapsibles, as one list.
    pub(super) fn collapsibles(&self, items: &[Node], width: usize) -> Block {
        let mut indent = 0;
        let mut columns = Vec::new();
        for item in items {
            let Node::Collapsible { icon, actions, .. } = item else {
                continue;
            };
            indent = indent.max(marks(icon.as_deref(), /*open*/ false).width());
            let sizes = self.action_widths(actions, width);
            if is_long(&sizes) {
                continue;
            }
            columns.resize(columns.len().max(sizes.len()), 0);
            for (column, size) in columns.iter_mut().zip(sizes) {
                *column = size.max(*column);
            }
        }
        let list = List {
            width,
            indent,
            beside: 2 * (total(&columns) + ROW_GAP) < width.saturating_sub(indent),
            columns,
        };
        let mut block = Block::default();
        for item in items {
            block.append(self.collapsible(item, &list));
        }
        block
    }

    fn collapsible(&self, item: &Node, list: &List) -> Block {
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
        let (drawn, beside) = self.actions(actions, list);
        let head = beside.map_or(width, |used| width - used - ROW_GAP);
        let title = self.title(Some(*focus), title, head.saturating_sub(indent).max(1));
        let mut marks = marks(icon.as_deref(), content.is_some());
        marks.spans[0].style = self.label(Some(*focus), marks.spans[0].style);
        // Where a neighbour has an icon, a title without one keeps its place.
        let pad = indent - marks.width();
        marks.spans.push(Span::raw(" ".repeat(pad)));
        let mut block = Block::plain(title).indented(indent);
        block.lines[0].spans.splice(..1, marks.spans);
        match beside {
            Some(used) => block = Block::beside(vec![(head, block), (used, drawn)]),
            None => block.append(drawn.indented(indent)),
        }
        // A column is too narrow for what an action's checks say.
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

    /// Draws one item's actions, with their width where they go beside the
    /// title. An action too wide for a column puts them all below it, at
    /// their own widths.
    fn actions(&self, actions: &[Node], list: &List) -> (Block, Option<usize>) {
        let own = self.action_widths(actions, list.width);
        let long = is_long(&own);
        let sizes = if long { &own } else { &list.columns };
        let beside = list.beside && !long && !actions.is_empty();
        let room = if beside {
            total(sizes)
        } else {
            list.width.saturating_sub(list.indent).max(1)
        };
        let mut block = Block::default();
        let mut row = Vec::new();
        let mut used = 0;
        for (action, size) in actions.iter().zip(sizes) {
            let size = (*size).min(room);
            if !row.is_empty() && used + size > room {
                block.append(Block::beside(std::mem::take(&mut row)));
                used = 0;
            }
            used += size + ROW_GAP;
            row.push((size, self.action(action, size, size)));
        }
        block.append(Block::beside(row));
        (block, beside.then_some(room))
    }

    /// The width each of `actions` has by itself. One that holds other
    /// components takes a line of its own, so it is never drawn to measure.
    fn action_widths(&self, actions: &[Node], width: usize) -> Vec<usize> {
        actions
            .iter()
            .map(|action| match action {
                Node::Button { .. }
                | Node::Text { .. }
                | Node::Icon(_)
                | Node::CheckBox { .. }
                | Node::Placeholder(_) => {
                    block_width(&self.action(action, /*least*/ 0, width).lines)
                }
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
                | Node::Slider { .. } => usize::MAX,
            })
            .collect()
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

fn is_long(sizes: &[usize]) -> bool {
    sizes.iter().any(|size| *size > WIDEST_ACTION)
}

/// The width of `sizes` side by side.
fn total(sizes: &[usize]) -> usize {
    sizes.iter().sum::<usize>() + ROW_GAP * sizes.len().saturating_sub(1)
}
