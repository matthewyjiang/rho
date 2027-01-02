//! One file's git patch as rows of the Diff panel.
//!
//! [`patch_rows`] turns `git diff` output for a single file into numbered
//! [`DiffRow`]s; [`patch_lines`] paints them with the same row painter as
//! tool cards, without the card's tree indent.

use ratatui::text::{Line, Span};
use rho_protocol::display::{DiffRow, DiffRowKind};

use super::{
    render::wrap_line_hard,
    theme::Theme,
    tool_diff::{gutter_width, push_diff_content_row, DiffRowFrame, DiffSyntax},
};
use rho_other_agents::presentation::diff::Hunk;

/// Rows for one file's patch.
///
/// Each hunk opens with a [`DiffRowKind::Skip`] row carrying the `@@`
/// line (git's function context is useful when jumping between hunks).
/// Header facts worth seeing (new/deleted mode, renames, binary notices) become
/// [`DiffRowKind::Meta`] rows; `diff --git`, `index`, and `---`/`+++` are
/// dropped because the panel already names the file.
pub(super) fn patch_rows(patch: &str) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    let mut hunk = Hunk::default();
    for line in patch.lines() {
        if hunk.is_open() {
            let row = hunk.row(line);
            rows.push(row.unwrap_or_else(|| DiffRow::new(DiffRowKind::Meta, None, line)));
            continue;
        }
        if let Some(opened) = Hunk::open(line) {
            hunk = opened;
            rows.push(DiffRow::new(DiffRowKind::Skip, None, line));
            continue;
        }
        if is_hidden_header(line) {
            continue;
        }
        rows.push(DiffRow::new(DiffRowKind::Meta, None, line));
    }
    rows
}

/// Styled rows at `width`, one column in from the left.
pub(super) fn patch_lines(path: &str, rows: &[DiffRow], width: usize) -> Vec<Line<'static>> {
    let indent = " ";
    let mut lines = Vec::new();
    let frame = DiffRowFrame {
        indent,
        gutter: gutter_width(rows),
        width,
    };
    let mut syntax = DiffSyntax::for_file(path);
    for row in rows {
        let style = match row.kind {
            DiffRowKind::Added | DiffRowKind::Removed | DiffRowKind::Context => {
                push_diff_content_row(&mut lines, row, frame, &mut syntax);
                continue;
            }
            DiffRowKind::Skip => {
                // A hunk gap desyncs multi-line token state; restart parsing.
                let _ = syntax.paint_row(row);
                Theme::accent()
            }
            DiffRowKind::Meta | DiffRowKind::File => Theme::dim(),
            // `Unknown`, or a kind a newer protocol adds.
            _ => Theme::dim(),
        };
        lines.extend(
            wrap_line_hard(&row.text, width.saturating_sub(indent.len()).max(1))
                .into_iter()
                .map(|chunk| Line::from(Span::styled(format!("{indent}{chunk}"), style))),
        );
    }
    lines
}

/// Header lines the name of the file already covers.
fn is_hidden_header(line: &str) -> bool {
    line.starts_with("diff --git ")
        || line.starts_with("index ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
}

#[cfg(test)]
#[path = "diff_pane_tests.rs"]
mod tests;
