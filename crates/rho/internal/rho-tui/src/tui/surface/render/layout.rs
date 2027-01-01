//! Pack nodes into a known number of cells. A leaf reserves a gutter for
//! focus; rows and columns share their children's gutters instead of adding one.
//! Every block keeps the focused control's rows in its own coordinates.
use std::ops::Range;

use super::{clip_line, Block, Node, Painter, TextRole, Theme, GUTTER};
use crate::tui::{
    feed_image::RenderedImagePlacement,
    render::spans_display_width,
    surface::tree::{Align, Justify, MediaKind, PictureSize, RowItem},
};
use ratatui::{
    style::Style,
    text::{Line, Span},
};

/// The narrowest frame: two rails, three columns of breathing room per side
/// and two cells of text.
pub(super) const MIN_FRAMED: usize = 10;
/// Cells a surface keeps free at its right for the gutter at its left.
pub(super) const MARGIN: usize = GUTTER;
// A text column needs room for a short word; a framed option also needs a
// button and its padding. Three options fit the 72-cell form, not a 60-col TTY.
const MIN_COLUMN: usize = 12;
const MIN_CARD: usize = 22;

impl Block {
    pub(super) fn plain(lines: Vec<Line<'static>>) -> Self {
        Self {
            lines,
            ..Self::default()
        }
    }

    pub(in crate::tui) fn append(&mut self, other: Self) {
        let top = self.lines.len();
        if let Some(range) = other.focus {
            self.focus = Some(top + range.start..top + range.end);
        }
        self.place(other.pictures, top, /*left*/ 0);
        self.place_sections(other.sections, top);
        self.lines.extend(other.lines);
    }

    /// Takes in `sections` of a block whose first row is at `top`.
    fn place_sections(&mut self, sections: Vec<(usize, Range<usize>)>, top: usize) {
        let sections = sections.into_iter();
        self.sections
            .extend(sections.map(|(stop, rows)| (stop, top + rows.start..top + rows.end)));
    }

    /// Takes in `pictures` of a block whose first cell is at `top` and `left`.
    fn place(&mut self, pictures: Vec<RenderedImagePlacement>, top: usize, left: usize) {
        let pictures = pictures.into_iter();
        self.pictures
            .extend(pictures.map(|picture| picture.moved(top, left)));
    }

    /// Adds what failed checks say, in view with the control above them.
    pub(super) fn append_checks(&mut self, checks: Vec<Line<'static>>) {
        let above = self.lines.len();
        self.lines.extend(checks);
        if let Some(focus) = self.focus.as_mut().filter(|focus| focus.end == above) {
            focus.end = self.lines.len();
        }
    }

    pub(in crate::tui) fn indented(mut self, indent: usize) -> Self {
        if indent > 0 {
            for line in &mut self.lines {
                line.spans.insert(0, Span::raw(" ".repeat(indent)));
            }
            let pictures = std::mem::take(&mut self.pictures);
            self.place(pictures, /*top*/ 0, indent);
        }
        self
    }

    /// Its lines in a rounded border `width` columns wide, or as they are
    /// where no border fits. `left` is the left rail and what follows it.
    pub(super) fn framed(mut self, width: usize, border: Style, left: &'static str) -> Self {
        if width >= MIN_FRAMED {
            self.focus = self.focus.map(|range| range.start + 1..range.end + 1);
            let sections = std::mem::take(&mut self.sections);
            self.place_sections(sections, /*top*/ 1);
            self.lines = framed(self.lines, width, border, left);
            let pictures = std::mem::take(&mut self.pictures);
            self.place(pictures, /*top*/ 1, left.chars().count());
        }
        self
    }

    /// Blocks side by side, each at the column it is given.
    pub(super) fn beside(cells: Vec<(usize, Self)>, align: Align) -> Self {
        let height = cells.iter().map(|(_, block)| block.lines.len()).max();
        let mut joined = Self {
            lines: vec![Line::default(); height.unwrap_or(0)],
            ..Self::default()
        };
        for (x, block) in cells {
            let top = offset(joined.lines.len() - block.lines.len(), align);
            if let Some(range) = block.focus {
                joined.focus = Some(top + range.start..top + range.end);
            }
            joined.place(block.pictures, top, x);
            joined.place_sections(block.sections, top);
            for (line, row) in joined.lines.iter_mut().skip(top).zip(block.lines) {
                let pad = x.saturating_sub(spans_display_width(&line.spans));
                if pad > 0 {
                    line.spans.push(Span::raw(" ".repeat(pad)));
                }
                line.spans.extend(row.spans);
            }
        }
        joined
    }
}

impl Painter<'_> {
    pub(super) fn control(&self, lines: Vec<Line<'static>>, focus: Option<usize>) -> Block {
        Block {
            focus: self.is_focused(focus).then_some(0..lines.len()),
            ..Block::plain(lines)
        }
    }

    pub(super) fn group(&self, child: &Node, outer: usize) -> Block {
        if self.inside_card || outer < MIN_FRAMED {
            return self.card(child, outer);
        }
        let painter = Painter {
            inside_card: true,
            margin: 0,
            ..*self
        };
        painter
            .card(child, outer - 3)
            .framed(outer, Theme::dim(), "│")
    }

    /// A card's content. A column that opens with a line of bold text has
    /// that line as its title.
    pub(super) fn card(&self, content: &Node, width: usize) -> Block {
        match content {
            Node::Column { children, align } => self.column(children, width, *align, Titled::Yes),
            content => self.block(content, width),
        }
    }

    /// Children stacked, with a blank line between any two that do not
    /// belong together.
    pub(super) fn column(
        &self,
        children: &[Node],
        width: usize,
        align: Align,
        titled: Titled,
    ) -> Block {
        let mut column = Block::default();
        let mut above: Option<&Node> = None;
        let (list, needs) = self.list(children.iter(), width);
        for (index, (child, needed)) in children.iter().zip(needs).enumerate() {
            let block = self.placed(child, width, align, |room| match child {
                Node::Text {
                    text,
                    role: TextRole::Body,
                } if titled == Titled::Yes && index == 0 && is_bold_line(text) => {
                    let title = self.text(text, TextRole::Heading, self.inset(width));
                    Block::plain(self.lead(title, /*focus*/ None, /*at*/ 0))
                }
                Node::Collapsible { .. } => self.collapsible(child, needed, &list),
                child => self.block(child, room),
            });
            if block.lines.is_empty() {
                continue;
            }
            if above.is_some_and(|above| self.stands_apart(above, child)) {
                column.lines.push(Line::default());
            }
            column.append(block);
            above = Some(child);
        }
        column
    }

    /// Whether a blank line goes between `above` and `below`. A picture has one
    /// also where its description would sit tight.
    pub(super) fn stands_apart(&self, above: &Node, below: &Node) -> bool {
        !sits_tight(above, below) || self.keeps_picture(below) && !is_rule(above)
    }

    /// `child` as `draw` draws it in the room it gets, where `align` puts it
    /// in a column of `width`.
    pub(super) fn placed(
        &self,
        child: &Node,
        width: usize,
        align: Align,
        draw: impl FnOnce(usize) -> Block,
    ) -> Block {
        let natural = match align {
            Align::Start | Align::Stretch => width,
            Align::Center | Align::End => self.natural(child, width),
        };
        // A row or column that is placed gets only the width it needs.
        // Given more, it would place its own children in the rest again.
        let room = match child {
            Node::Row { .. } | Node::Column { .. } => natural,
            _ => width,
        };
        let block = draw(room);
        // A list fills the column, however narrow its items are.
        let filled = block_width(&block.lines).max(natural);
        block.indented(offset(width.saturating_sub(filled), align))
    }

    // Measure leaves, not whole subtrees. Laying out a nested row at full
    // width and again at its share would double work at every level. A row or
    // column drawn at this width must look as it does at `width`, but for the
    // room to spare. Display math does not quite: it is centered in what it
    // gets, and that padding counts here.
    fn natural(&self, node: &Node, width: usize) -> usize {
        // Measuring must not take the marker of the row it is in.
        let drawn_width = || {
            let measuring = Painter { row: None, ..*self };
            block_width(&measuring.block(node, width).lines).min(width)
        };
        match node {
            Node::Column { children, .. } => children
                .iter()
                .map(|child| match child {
                    // It is one column wide only between the cells of a row.
                    Node::VerticalRule => width,
                    child => self.natural(child, width),
                })
                .max()
                .unwrap_or(0),
            // It shares out all the width it gets.
            Node::Row { items, justify, .. }
                if *justify == Justify::Stretch
                    || items.iter().any(|item| item.weight.is_some()) =>
            {
                width
            }
            Node::Row { items, .. } => items
                .iter()
                .map(|item| self.natural(&item.node, width))
                .sum::<usize>()
                .saturating_add(self.seam(items) * items.len().saturating_sub(1))
                .min(width),
            Node::Card(_)
            | Node::LongList(_)
            | Node::Tabs { .. }
            | Node::Modal {
                content: Some(_), ..
            }
            | Node::Collapsible { .. }
            | Node::Field { .. }
            | Node::Divider => width,
            Node::VerticalRule => self.gutter() + 1,
            // Its box, not its lines, which say nothing of a picture's width.
            Node::Media { kind, url, .. } => {
                match self.picture_width(*kind, url, self.inset(width)) {
                    Some(columns) => (self.gutter() + columns).min(width),
                    None => drawn_width(),
                }
            }
            Node::Text { .. }
            | Node::Icon(_)
            | Node::Modal { content: None, .. }
            | Node::Button { .. }
            | Node::CheckBox { .. }
            | Node::Choices { .. }
            | Node::Slider { .. }
            | Node::Placeholder(_) => drawn_width(),
        }
    }

    pub(super) fn row(
        &self,
        items: &[RowItem],
        width: usize,
        justify: Justify,
        align: Align,
    ) -> Block {
        let seam = self.seam(items);
        let space = width.saturating_sub(seam * items.len().saturating_sub(1));
        let natural = items
            .iter()
            .map(|item| self.natural(&item.node, width))
            .collect::<Vec<_>>();
        let small: Vec<_> = items
            .iter()
            .map(|item| self.is_small_picture(&item.node))
            .collect();
        let Some(sizes) = shares(items, natural, &small, space, justify) else {
            let mut stacked = Block::default();
            let mut above: Option<&Node> = None;
            for item in items {
                let block = self.block(&item.node, width);
                if block.lines.is_empty() {
                    continue;
                }
                if above.is_some_and(|above| !is_rule(above) && !is_rule(&item.node)) {
                    stacked.lines.push(Line::default());
                }
                stacked.append(block);
                above = Some(&item.node);
            }
            return stacked;
        };
        let extra = space.saturating_sub(sizes.iter().sum());
        let count = items.len();
        // Another item, not the margin, is at the right of a cell.
        let cell = Painter { margin: 0, ..*self };
        let mut x = 0;
        let mut cells = Vec::with_capacity(count);
        for (i, (item, size)) in items.iter().zip(sizes).enumerate() {
            let shift = match justify {
                Justify::End => extra,
                Justify::Center => extra / 2,
                Justify::Around => extra * (2 * i + 1) / (2 * count),
                Justify::Between if count > 1 => extra * i / (count - 1),
                Justify::Evenly => extra * (i + 1) / (count + 1),
                Justify::Start | Justify::Stretch | Justify::Between => 0,
            };
            let cell = match item.node {
                // Drawn again below, as high as the row, with its marker.
                Node::VerticalRule => Painter { row: None, ..cell },
                _ => cell,
            };
            cells.push((x + shift, cell.block(&item.node, size.max(1))));
            x += size + seam;
        }
        let height = cells.iter().map(|(_, block)| block.lines.len()).max();
        for ((_, block), item) in cells.iter_mut().zip(items) {
            if matches!(item.node, Node::VerticalRule) {
                let rule = Line::from(Span::styled("│", Theme::dim()));
                block.lines = self.lead(
                    vec![rule; height.unwrap_or(1)],
                    /*focus*/ None,
                    /*at*/ 0,
                );
            }
        }
        Block::beside(cells, align)
    }

    fn is_small_picture(&self, node: &Node) -> bool {
        let small = MediaKind::Image(Some(PictureSize::Small));
        matches!(node, Node::Media { kind, .. } if *kind == small) && self.keeps_picture(node)
    }

    /// The columns between two items of a row, besides the item's own gutter.
    /// They make up for a nested card's narrower gutter, so items stand as far
    /// apart there as outside, and set buttons and cards one column further.
    fn seam(&self, items: &[RowItem]) -> usize {
        let boxes = items
            .iter()
            .all(|item| matches!(item.node, Node::Button { .. } | Node::Card(_)));
        GUTTER - self.gutter() + usize::from(boxes)
    }
}

/// The width of each child, or `None` where they have to stack. Unweighted
/// children keep their natural widths beside weighted ones if that leaves
/// those enough room, and share the width with them otherwise. `small` marks
/// the small pictures, which keep their widths if that leaves enough room.
fn shares(
    items: &[RowItem],
    natural: Vec<usize>,
    small: &[bool],
    space: usize,
    justify: Justify,
) -> Option<Vec<usize>> {
    let weighted = items.iter().any(|item| item.weight.is_some());
    let cards = items.iter().all(|item| matches!(item.node, Node::Card(_)));
    let stretched = weighted || cards || justify == Justify::Stretch;
    if !stretched && natural.iter().sum::<usize>() <= space {
        return Some(natural);
    }
    let beside = weighted.then(|| divide(items, &natural, small, space, /*unweighted*/ 0.));
    beside
        .flatten()
        .or_else(|| divide(items, &natural, small, space, /*unweighted*/ 1.))
        .or_else(|| {
            let kept = vec![false; items.len()];
            divide(items, &natural, &kept, space, /*unweighted*/ 1.)
        })
}

/// Divides `space` by weight, where a child without one counts `unweighted`.
/// A child of weight 0 keeps its natural width. Without a weight, so do icons,
/// rules and each one in `kept`.
fn divide(
    items: &[RowItem],
    natural: &[usize],
    kept: &[bool],
    space: usize,
    unweighted: f64,
) -> Option<Vec<usize>> {
    let weights: Vec<f64> = items
        .iter()
        .zip(kept)
        .map(|(item, kept)| {
            let kept = *kept || matches!(item.node, Node::Icon(_) | Node::VerticalRule);
            item.weight.unwrap_or(if kept { 0. } else { unweighted })
        })
        .collect();
    let mut sizes = natural.to_vec();
    let whole = weights
        .iter()
        .zip(natural)
        .filter(|(weight, _)| **weight == 0.);
    let mut available = space.checked_sub(whole.map(|(_, size)| size).sum())?;
    let mut remaining: f64 = weights.iter().sum();
    for ((item, size), weight) in items.iter().zip(&mut sizes).zip(weights) {
        if weight == 0. {
            continue;
        }
        let minimum = if matches!(item.node, Node::Card(_)) {
            MIN_CARD
        } else {
            MIN_COLUMN.min(*size)
        };
        *size = ((weight / remaining * available as f64).round() as usize).min(available);
        if *size < minimum {
            return None;
        }
        remaining -= weight;
        available -= *size;
    }
    Some(sizes)
}

/// Whether a column's first child is the title of the card it fills.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Titled {
    Yes,
    No,
}

/// Whether `text` is one line of markdown, all of it bold.
fn is_bold_line(text: &str) -> bool {
    let text = text.trim();
    text.strip_prefix("**")
        .and_then(|rest| rest.strip_suffix("**"))
        .is_some_and(|inner| !inner.is_empty() && !inner.contains("**") && !inner.contains('\n'))
}

fn is_rule(node: &Node) -> bool {
    matches!(node, Node::Divider | Node::VerticalRule)
}

/// Whether `below` follows `above` in a column with no blank line between:
/// a divider and its neighbors, lines of text, a run of checkboxes, and
/// Collapsibles.
pub(super) fn sits_tight(above: &Node, below: &Node) -> bool {
    let prose = |node: &Node| {
        matches!(
            node,
            Node::Text { .. } | Node::Icon(_) | Node::Media { .. } | Node::Placeholder(_)
        )
    };
    let checkbox = |node: &Node| matches!(node, Node::CheckBox { .. });
    is_rule(above)
        || is_rule(below)
        || (prose(above) && prose(below))
        || (checkbox(above) && checkbox(below))
        || matches!(
            (above, below),
            (Node::Collapsible { .. }, Node::Collapsible { .. })
        )
}

/// The width a surface's frame leaves between its rails, with a cell of air
/// beside each.
pub(super) const fn frame_inner(width: usize) -> usize {
    if width < MIN_FRAMED {
        width
    } else {
        width - 4
    }
}

fn framed(
    content: Vec<Line<'static>>,
    width: usize,
    border: Style,
    left: &'static str,
) -> Vec<Line<'static>> {
    let right = " │";
    let inner = width - left.chars().count() - right.chars().count();
    let rule = "─".repeat(width - 2);
    let mut lines = Vec::with_capacity(content.len() + 2);
    lines.push(Line::from(Span::styled(format!("╭{rule}╮"), border)));
    for line in content {
        let mut line = clip_line(line, inner);
        let pad = inner.saturating_sub(spans_display_width(&line.spans));
        line.spans.insert(0, Span::styled(left, border));
        line.spans.push(Span::raw(" ".repeat(pad)));
        line.spans.push(Span::styled(right, border));
        lines.push(line);
    }
    lines.push(Line::from(Span::styled(format!("╰{rule}╯"), border)));
    lines
}

pub(super) fn block_width(lines: &[Line<'static>]) -> usize {
    lines
        .iter()
        .map(|line| spans_display_width(&line.spans))
        .max()
        .unwrap_or(0)
}

fn offset(space: usize, align: Align) -> usize {
    match align {
        Align::Center => space / 2,
        Align::End => space,
        Align::Start | Align::Stretch => 0,
    }
}
