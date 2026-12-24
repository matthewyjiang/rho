//! Unified diffs parsed into the compact rows of a tool card's diff body.

use rho_protocol::display::{DiffRow, DiffRowKind};
use similar::DiffableStr;

/// One file section from a unified diff parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParsedDiffFile {
    pub(crate) path: String,
    pub(crate) rows: Vec<DiffRow>,
}

/// Kind of file change represented by a [`DiffCardFile`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DiffCardChange {
    /// Add or update content, including moves that keep body rows.
    #[default]
    Content,
    /// Delete a file. Body rows are usually empty during a streamed preview.
    Delete,
}

/// One file section ready for a FileDiff tool card body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiffCardFile {
    pub(crate) path: String,
    /// Prior path when this section is a move/rename.
    pub(crate) source_path: Option<String>,
    pub(crate) change: DiffCardChange,
    /// Present when the section has known addition/removal counts.
    pub(crate) stats: Option<(u64, u64)>,
    pub(crate) rows: Vec<DiffRow>,
}

impl DiffCardFile {
    /// Path shown in headers and multi-file body headings.
    pub(crate) fn display_path(&self) -> String {
        match &self.source_path {
            Some(source) if source != &self.path => format!("{source} → {}", self.path),
            _ => self.path.clone(),
        }
    }
}

impl From<ParsedDiffFile> for DiffCardFile {
    fn from(file: ParsedDiffFile) -> Self {
        Self {
            path: file.path,
            source_path: None,
            change: DiffCardChange::Content,
            stats: Some(row_stats(&file.rows)),
            rows: file.rows,
        }
    }
}

/// The hunk a unified diff's reader is in. It takes as many lines as the
/// hunk's `@@` header counts, so a removed `-- comment` or an added `++x`
/// line is never mistaken for a file header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Hunk {
    next_old: u32,
    old_left: u32,
    next_new: u32,
    new_left: u32,
}

impl Hunk {
    /// The hunk a `@@ -a[,b] +c[,d] @@` line opens; `None` for any other
    /// line. An omitted length means one line.
    pub(crate) fn open(line: &str) -> Option<Self> {
        let (ranges, _) = line.strip_prefix("@@ ")?.split_once(" @@")?;
        let (old, new) = ranges.split_once(' ')?;
        let range = |range: &str, sign: char| -> Option<(u32, u32)> {
            let range = range.strip_prefix(sign)?;
            match range.split_once(',') {
                Some((start, len)) => Some((start.parse().ok()?, len.parse().ok()?)),
                None => Some((range.parse().ok()?, 1)),
            }
        };
        let (next_old, old_left) = range(old, '-')?;
        let (next_new, new_left) = range(new, '+')?;
        Some(Self {
            next_old,
            old_left,
            next_new,
            new_left,
        })
    }

    /// Whether the next line is the hunk's.
    pub(crate) fn is_open(&self) -> bool {
        self.old_left > 0 || self.new_left > 0
    }

    /// The row of `line`, the hunk's next one; `None` for a line of neither
    /// file, as `\ No newline at end of file` is.
    pub(crate) fn row(&mut self, line: &str) -> Option<DiffRow> {
        let kind = match line.as_bytes().first() {
            Some(b'+') => DiffRowKind::Added,
            Some(b'-') => DiffRowKind::Removed,
            // Some tools strip an empty context line's leading space.
            Some(b' ') | None => DiffRowKind::Context,
            Some(_) => return None,
        };
        let number = match kind {
            DiffRowKind::Removed => self.next_old,
            _ => self.next_new,
        };
        if kind != DiffRowKind::Added {
            self.next_old += 1;
            self.old_left = self.old_left.saturating_sub(1);
        }
        if kind != DiffRowKind::Removed {
            self.next_new += 1;
            self.new_left = self.new_left.saturating_sub(1);
        }
        Some(DiffRow::new(
            kind,
            Some(number),
            line.get(1..).unwrap_or_default(),
        ))
    }
}

/// Parse a unified diff once; callers derive stats, body rows, and path counts.
pub(crate) fn parse_unified_diff(diff: &str) -> Vec<ParsedDiffFile> {
    let mut files: Vec<ParsedDiffFile> = Vec::new();
    let mut old_path: Option<String> = None;
    let mut hunk = Hunk::default();

    // Split as the diffs are written: `similar` ends a line at a lone `\r`
    // too, and a hunk counts it so.
    for line in diff.tokenize_lines() {
        let line = line.trim_end_matches(['\r', '\n']);
        if hunk.is_open() {
            if let (Some(row), Some(file)) = (hunk.row(line), files.last_mut()) {
                file.rows.push(row);
            }
        } else if let Some(path) = minus_file_path(line) {
            old_path = Some(path);
        } else if let Some(new_path) = plus_file_path(line) {
            files.push(ParsedDiffFile {
                path: display_diff_path(old_path.take().as_deref(), &new_path),
                rows: Vec::new(),
            });
        } else if let Some(opened) = Hunk::open(line) {
            hunk = opened;
            // A second hunk means skipped lines; mark the gap so the row
            // numbers do not look like a contiguous run.
            if let Some(file) = files.last_mut().filter(|file| !file.rows.is_empty()) {
                file.rows.push(DiffRow::new(DiffRowKind::Skip, None, "⋯"));
            }
        }
    }
    files
}

/// `+added -removed` counts of a diff's `rows`.
pub(crate) fn row_stats(rows: &[DiffRow]) -> (u64, u64) {
    rows.iter()
        .fold((0, 0), |(added, removed), row| match row.kind {
            DiffRowKind::Added => (added + 1, removed),
            DiffRowKind::Removed => (added, removed + 1),
            DiffRowKind::Context | DiffRowKind::File | DiffRowKind::Skip | DiffRowKind::Meta => {
                (added, removed)
            }
            // `Unknown`, or a kind a newer protocol adds: neither count.
            _ => (added, removed),
        })
}

/// Collapse a unified diff to numbered add/remove/context rows for the card body.
pub(crate) fn compact_diff_rows(diff: &str, include_file_headers: bool) -> Vec<DiffRow> {
    compact_diff_rows_from_files(&parse_unified_diff(diff), include_file_headers)
}

/// Build compact body rows from an already-parsed unified diff.
fn compact_diff_rows_from_files(
    files: &[ParsedDiffFile],
    include_file_headers: bool,
) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    for file in files {
        if include_file_headers {
            rows.push(DiffRow::file_header(file.path.clone(), None));
        }
        rows.extend(file.rows.iter().cloned());
    }
    rows
}

/// Build compact body rows from card-facing file sections.
///
/// When `include_file_headers` is true, each section starts with a File row.
/// Content sections keep known `+N -M` counts on the row's structured `stats`
/// field so multi-file cards can drop separate DiffStat facts without losing
/// identity or counts (and without encoding stats into path text).
pub(crate) fn compact_diff_rows_from_card_files(
    files: &[DiffCardFile],
    include_file_headers: bool,
) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    for file in files {
        if include_file_headers {
            let stats = match (file.change, file.stats) {
                (DiffCardChange::Content, stats) => stats,
                _ => None,
            };
            rows.push(DiffRow::file_header(file.display_path(), stats));
        }
        rows.extend(file.rows.iter().cloned());
    }
    rows
}

/// Prefer the surviving path: new path unless the file was deleted.
fn display_diff_path(old_path: Option<&str>, new_path: &str) -> String {
    if new_path == "/dev/null" {
        old_path.unwrap_or(new_path).to_string()
    } else {
        new_path.to_string()
    }
}

fn strip_diff_path(line: &str, prefixes: &[&str]) -> Option<String> {
    for prefix in prefixes {
        if let Some(path) = line.strip_prefix(prefix) {
            let path = path.split('\t').next().unwrap_or(path).trim();
            if !path.is_empty() {
                return Some(path.to_string());
            }
        }
    }
    None
}

fn minus_file_path(line: &str) -> Option<String> {
    if line.starts_with("--- /dev/null") {
        return Some("/dev/null".into());
    }
    strip_diff_path(line, &["--- a/", "--- b/", "--- "])
}

fn plus_file_path(line: &str) -> Option<String> {
    if line.starts_with("+++ /dev/null") {
        return Some("/dev/null".into());
    }
    strip_diff_path(line, &["+++ b/", "+++ a/", "+++ "])
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;
