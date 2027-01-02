use std::{ops::Range, sync::Arc};

use ratatui::layout::{Position, Rect};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CodeBlockCopyTarget {
    pub(super) line: usize,
    pub(super) columns: Range<usize>,
    pub(super) text: Arc<str>,
}

/// Copy button produced with a row of text: line index, columns, payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CopyHit {
    /// Line index in the painted lines, before any visible-start skip.
    pub row: usize,
    pub columns: Range<usize>,
    pub text: String,
}

impl CopyHit {
    /// Hit-test a pointer against this target as painted at `origin`, skipping
    /// `start` lines the same way the renderer does.
    pub(super) fn text_at(
        &self,
        origin: Rect,
        start: usize,
        column: u16,
        row: u16,
    ) -> Option<&str> {
        if !origin.contains(Position { x: column, y: row }) {
            return None;
        }
        let line = start.saturating_add(row.saturating_sub(origin.y) as usize);
        if line != self.row {
            return None;
        }
        let rel_col = column.saturating_sub(origin.x) as usize;
        self.columns
            .contains(&rel_col)
            .then_some(self.text.as_str())
    }
}
