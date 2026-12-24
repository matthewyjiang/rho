//! Compose surface rows and keep the focused control's range in the same coordinates.

use super::{
    buttons::{ActionColumns, MARKER},
    framed, icon_glyph, push_failures, side_by_side, Block, Node, Painter, Theme, MIN_FRAMED,
    ROW_GAP,
};
use crate::tui::markdown::{
    push_wrapped_markdown_without_copy_button, CodeFenceState, StreamLineStart,
};
use ratatui::{
    style::Style,
    text::{Line, Span},
};

impl Block {
    pub(super) fn plain(lines: Vec<Line<'static>>) -> Self {
        Self { lines, focus: None }
    }

    pub(super) fn append(&mut self, other: Self) {
        if let Some(range) = other.focus {
            let top = self.lines.len();
            self.focus = Some(top + range.start..top + range.end);
        }
        self.lines.extend(other.lines);
    }

    pub(super) fn indented(mut self, indent: usize) -> Self {
        for line in &mut self.lines {
            line.spans.insert(0, Span::raw(" ".repeat(indent)));
        }
        self
    }

    pub(super) fn framed(mut self, width: usize, border: Style) -> Self {
        if width >= MIN_FRAMED {
            self.focus = self.focus.map(|range| range.start + 1..range.end + 1);
            self.lines = framed(self.lines, width, border);
        }
        self
    }

    pub(super) fn beside(columns: Vec<(usize, Self)>) -> Self {
        let focus = columns.iter().find_map(|(_, block)| block.focus.clone());
        let lines = side_by_side(
            columns
                .into_iter()
                .map(|(width, block)| (width, block.lines))
                .collect(),
        );
        Self { lines, focus }
    }
}

impl Painter<'_> {
    pub(super) fn control(&self, lines: Vec<Line<'static>>, focus: Option<usize>) -> Block {
        Block {
            focus: self.is_focused(focus).then_some(0..lines.len()),
            lines,
        }
    }

    /// One item of the run that `columns` measured.
    pub(super) fn collapsible(
        &self,
        focus: usize,
        title: &str,
        icon: Option<&str>,
        actions: &[Node],
        content: Option<&Node>,
        columns: &ActionColumns,
    ) -> Block {
        let ActionColumns { width, indent, .. } = *columns;
        let marker = if content.is_some() { "▾" } else { "▸" };
        let marker_style = self.label(Some(focus), Theme::accent());
        let mut prefix = vec![Span::styled(format!("{marker} "), marker_style)];
        // Where a neighbour has an icon, a title without one keeps its place.
        prefix.push(match icon {
            Some(name) => Span::styled(format!("{} ", icon_glyph(name)), Theme::accent()),
            None => Span::raw(" ".repeat(indent - MARKER)),
        });
        let style = self.label(Some(focus), Theme::text());
        let (drawn, beside) = self.actions(actions, columns);
        let head = beside.map_or(width, |used| width - used - ROW_GAP);
        let mut lines = Vec::new();
        push_wrapped_markdown_without_copy_button(
            &mut lines,
            title,
            head.saturating_sub(indent).max(1),
            &mut CodeFenceState::default(),
            StreamLineStart::Fresh,
        );
        if lines.is_empty() {
            lines.push(Line::default());
        }
        for line in &mut lines {
            for span in &mut line.spans {
                span.style = span.style.patch(style);
            }
            line.spans.insert(0, Span::raw(" ".repeat(indent)));
        }
        lines[0].spans.splice(..1, prefix);
        let mut result = Block::plain(lines);
        match beside {
            Some(used) => result = Block::beside(vec![(head, result), (used, drawn)]),
            None => result.append(drawn.indented(indent)),
        }
        let inner = width.saturating_sub(indent).max(1);
        // A column is too narrow for what a button's checks say.
        for action in actions {
            if let Node::Button { failures, .. } = action {
                let mut lines = Vec::new();
                push_failures(&mut lines, failures, inner);
                result.append(Block::plain(lines).indented(indent));
            }
        }
        if let Some(focus) = &mut result.focus {
            focus.end = result.lines.len();
        }
        if let Some(content) = content {
            result.append(self.block(content, inner).indented(indent));
        }
        if self.is_focused(Some(focus)) {
            result.focus = Some(0..result.lines.len());
        }
        result
    }
}
