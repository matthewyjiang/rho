//! Plain-text card bodies, such as command output, folded in wrapped rows.

use super::{estimate_plain_body_rows, push_body_line, ChildGroup};
use crate::tui::{theme::Theme, tool_diff};

/// Which rows of a long body a folded card keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keep {
    Start,
    /// Some of the start and more of the end, where a command says what went
    /// wrong.
    StartAndEnd,
}

pub(super) struct LinesBodyRender {
    pub(super) groups: Vec<ChildGroup>,
    pub(super) total_rows: usize,
    /// Rows painted before the hidden ones.
    pub(super) start_rows: usize,
}

/// Paints the rows that fit in `paint_remaining`; the rest only counts.
pub(super) fn render_lines_body(
    body: &[String],
    keep: Keep,
    width: usize,
    paint_remaining: &mut usize,
) -> LinesBodyRender {
    let lines = tool_diff::logical_lines(body);
    let total_rows = lines
        .iter()
        .map(|line| estimate_plain_body_rows(line, width))
        .fold(0usize, usize::saturating_add);
    let budget = (*paint_remaining).min(total_rows);
    *paint_remaining -= budget;
    let start_rows = match keep {
        Keep::StartAndEnd if budget < total_rows => budget / 4,
        Keep::Start | Keep::StartAndEnd => budget,
    };

    let paint = |line: &&str| {
        let mut rows = Vec::new();
        push_body_line(&mut rows, line, width, Theme::text());
        rows
    };
    let mut groups = Vec::new();
    let mut left = start_rows;
    for line in &lines {
        if left == 0 {
            break;
        }
        let mut rows = paint(line);
        rows.truncate(left);
        left -= rows.len();
        groups.push(ChildGroup::Plain(rows));
    }
    let mut end = Vec::new();
    let mut left = budget - start_rows;
    for line in lines.iter().rev() {
        if left == 0 {
            break;
        }
        let mut rows = paint(line);
        rows.drain(..rows.len().saturating_sub(left));
        left -= rows.len();
        end.push(ChildGroup::Plain(rows));
    }
    groups.extend(end.into_iter().rev());
    LinesBodyRender {
        groups,
        total_rows,
        start_rows,
    }
}
