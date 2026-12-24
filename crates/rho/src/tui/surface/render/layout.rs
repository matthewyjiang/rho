//! Compose surface rows and keep the focused control's range in the same coordinates.

use super::{
    block_width, display_width, framed, icon_glyph, side_by_side, Block, Node, Painter, Theme,
    MIN_COLUMN, MIN_FRAMED, ROW_GAP,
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

    pub(super) fn collapsible(
        &self,
        focus: usize,
        title: &str,
        icon: Option<&str>,
        actions: &[Node],
        content: Option<&Node>,
        width: usize,
    ) -> Block {
        let marker = if content.is_some() { "▾ " } else { "▸ " };
        let style = self.label(Some(focus), Theme::text());
        let mut prefix = vec![Span::styled(
            marker,
            self.label(Some(focus), Theme::accent()),
        )];
        if let Some(name) = icon {
            prefix.push(Span::styled(icon_glyph(name), Theme::accent()));
            prefix.push(Span::raw(" "));
        }
        let indent: usize = prefix.iter().map(|s| display_width(&s.content)).sum();
        let actions = self.row(actions, width, super::RowFit::Natural);
        let action_width = block_width(&actions.lines);
        let remaining = width.saturating_sub(action_width + ROW_GAP);
        let beside = action_width != 0 && remaining >= indent + MIN_COLUMN;
        let head = if beside { remaining } else { width };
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
        if beside {
            result = Block::beside(vec![(head, result), (action_width, actions)]);
        } else {
            result.append(actions);
        }
        if let Some(content) = content {
            let mut body = self.block(content, width.saturating_sub(indent).max(1));
            for line in &mut body.lines {
                line.spans.insert(0, Span::raw(" ".repeat(indent)));
            }
            result.append(body);
        }
        if self.is_focused(Some(focus)) {
            result.focus = Some(0..result.lines.len());
        }
        result
    }
}
