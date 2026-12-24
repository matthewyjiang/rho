//! Buttons, and the columns that line them up in a list of Collapsibles.

use super::{
    block_width, frame_inner, wrapped, Block, Button, ButtonVariant, Control, Node, Painter, Theme,
    MAX_WIDTH, ROW_GAP,
};
use ratatui::{
    style::Modifier,
    text::{Line, Span},
};

/// Cells on each side of a button's label. Every state uses them all, so
/// focus and an answer move nothing.
const EDGE: usize = 2;

/// The widest action that takes a column. Two of them and their gaps still
/// leave a title half of the widest surface.
const WIDEST_ACTION: usize = (frame_inner(MAX_WIDTH) / 2 - 2 * ROW_GAP) / 2;

/// Cells of a Collapsible's `▸`, and of its icon.
pub(super) const MARKER: usize = 2;

/// Where a run of neighbouring Collapsibles draws its actions, so that the
/// first ones line up, the second ones do, and so on.
pub(super) struct ActionColumns {
    /// The width of the whole run.
    pub(super) width: usize,
    /// Cells before every title, and before what is below it.
    pub(super) indent: usize,
    widths: Vec<usize>,
    /// Whether the columns leave titles at least half of the width. If not,
    /// every item has its actions below its title.
    beside: bool,
}

impl Painter<'_> {
    /// Draws every button, in a form and on a board. The label wraps within
    /// `width`; the button is as wide as its label, but at least `least`.
    pub(super) fn button(
        &self,
        focus: usize,
        label: &str,
        variant: ButtonVariant,
        least: usize,
        width: usize,
    ) -> Vec<Line<'static>> {
        let button = match self.view.tree.focusables.get(focus).map(|f| &f.control) {
            Some(Control::Button(button)) => button,
            _ => &Button::Invalid,
        };
        let strong = Theme::accent().add_modifier(Modifier::BOLD);
        let (mut edge, mut style) = match (button, variant) {
            (Button::Sent, _) | (Button::Ready { .. }, ButtonVariant::Primary) => (strong, strong),
            (Button::Ready { .. }, ButtonVariant::Default) => (Theme::dim(), Theme::text()),
            (Button::Ready { .. }, ButtonVariant::Borderless) => (
                Theme::dim(),
                Theme::accent().add_modifier(Modifier::UNDERLINED),
            ),
            (Button::Invalid, _) => (Theme::dim(), Theme::dim()),
            (Button::Locked, _) => (
                Theme::dim(),
                Theme::dim().add_modifier(Modifier::CROSSED_OUT),
            ),
        };
        if self.is_focused(Some(focus)) {
            // Reversed, not a background color, which NO_COLOR would drop.
            edge = strong.add_modifier(Modifier::REVERSED);
            style = style.patch(edge);
        }
        let (open, close) = match (button, variant) {
            (Button::Sent, _) => ("✓ ", "  "),
            (_, ButtonVariant::Primary) => ("[[", "]]"),
            (_, ButtonVariant::Default) => ("[ ", " ]"),
            (_, ButtonVariant::Borderless) => ("  ", "  "),
        };
        let mut lines = wrapped(label, width.saturating_sub(2 * EDGE).max(1), style);
        if lines.is_empty() {
            lines.push(Line::default());
        }
        let inner = block_width(&lines).max(least.saturating_sub(2 * EDGE));
        let last = lines.len() - 1;
        for (index, line) in lines.iter_mut().enumerate() {
            let pad = " ".repeat(inner - line.width());
            let open = if index == 0 { open } else { "  " };
            let close = if index == last { close } else { "  " };
            line.spans.insert(0, Span::styled(open, edge));
            line.spans.push(Span::styled(format!("{pad}{close}"), edge));
        }
        lines
    }

    /// Measures the Collapsibles that `nodes` opens with.
    pub(super) fn action_columns(&self, nodes: &[Node], width: usize) -> ActionColumns {
        let mut widths = Vec::new();
        let mut indent = 0;
        for node in nodes {
            let Node::Collapsible { icon, actions, .. } = node else {
                break;
            };
            indent = indent.max(MARKER * (1 + usize::from(icon.is_some())));
            let sizes = self.action_widths(actions, width);
            if is_long(&sizes) {
                continue;
            }
            widths.resize(widths.len().max(sizes.len()), 0);
            for (column, size) in widths.iter_mut().zip(sizes) {
                *column = size.max(*column);
            }
        }
        ActionColumns {
            width,
            indent,
            beside: 2 * (total(&widths) + ROW_GAP) <= width,
            widths,
        }
    }

    /// Draws one item's actions in `columns`, with their width where they go
    /// beside the title. An action too wide for a column puts them all below
    /// it, at their own widths.
    pub(super) fn actions(
        &self,
        actions: &[Node],
        columns: &ActionColumns,
    ) -> (Block, Option<usize>) {
        let own = self.action_widths(actions, columns.width);
        let long = is_long(&own);
        let sizes = if long { &own } else { &columns.widths };
        let beside = columns.beside && !long && !actions.is_empty();
        let room = if beside {
            total(sizes)
        } else {
            columns.width.saturating_sub(columns.indent).max(1)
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

    /// One action. Whatever is no button starts where a button's label does.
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
                .block(node, width.saturating_sub(EDGE).max(1))
                .indented(EDGE),
        }
    }
}

fn is_long(sizes: &[usize]) -> bool {
    sizes.iter().any(|size| *size > WIDEST_ACTION)
}

/// The width of `sizes` side by side.
fn total(sizes: &[usize]) -> usize {
    sizes.iter().sum::<usize>() + ROW_GAP * sizes.len().saturating_sub(1)
}
