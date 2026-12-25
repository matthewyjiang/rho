//! Exact string matching and file replacement for `str_replace`.

use std::{ops::Range, path::Path, sync::Arc};

use crate::{
    diff::unified_diff,
    file_mutation::{normalize_newlines, preferred_line_ending, FileMutationOutcome},
    host_files::{CommitError, HostTextFiles, TextRoute},
    text_view::{changed_places, lines_holding, Receipt, Splice},
    tool::*,
};

/// Apply one string replacement to an existing file. The rewrite commits only
/// if the file still holds the text the match ran against.
pub(crate) async fn str_replace_content(
    path: &Path,
    display_path: &str,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
    max_output_bytes: usize,
    host_files: Option<&Arc<dyn HostTextFiles>>,
) -> Result<FileMutationOutcome, ToolError> {
    validate_edit_args(old_string, new_string)?;

    let route = TextRoute::for_path(host_files, path);
    let original = route.read(path, display_path).await?;
    let spans = replacement_spans(&original, old_string);
    validate_match_count(display_path, &original, &spans, replace_all)?;
    let replacement = match_file_eol(&original, new_string);
    let (sent, splices) = replace_spans(&original, &spans, &replacement);
    let places = changed_places(&original, &sent, &splices);

    let updated = route
        .commit(path, display_path, original.as_bytes(), &sent)
        .await
        .map_err(|error| match error {
            CommitError::PathChanged => ToolError::Message(format!(
                "edit {display_path} failed: path changed after validation"
            )),
            CommitError::Changed { .. } => ToolError::Message(format!(
                "edit {display_path} failed: file changed during edit"
            )),
            CommitError::Failed(error) => error,
        })?;

    let diff = unified_diff(&original, &updated, display_path, /*created*/ false);
    let replaced = spans.len();
    let Receipt {
        length,
        changed,
        detail,
    } = Receipt::new(&places, &sent, &updated);
    Ok(FileMutationOutcome {
        content: truncate(
            format!(
                "edited {display_path} ({length}); replaced {replaced} occurrence(s): {changed}\n{detail}"
            ),
            max_output_bytes,
        ),
        display_paths: vec![display_path.to_string()],
        diff,
        file_changes: vec![rho_sdk::tool::ToolFileChange::modified(
            path, original, updated,
        )],
    })
}

pub(super) fn validate_edit_args(old_string: &str, new_string: &str) -> Result<(), ToolError> {
    if old_string.is_empty() {
        return Err(ToolError::Message("old_string must not be empty".into()));
    }
    if normalize_newlines(old_string) == normalize_newlines(new_string) {
        return Err(ToolError::Message(
            "old_string and new_string are identical after newline normalization; nothing to change".into(),
        ));
    }
    Ok(())
}

fn validate_match_count(
    display_path: &str,
    content: &str,
    spans: &[Range<usize>],
    replace_all: bool,
) -> Result<(), ToolError> {
    let actual = spans.len();
    if replace_all {
        if actual == 0 {
            return Err(ToolError::Message(format!(
                "edit {display_path} failed: missing match: found 0 occurrence(s)"
            )));
        }
        return Ok(());
    }
    if actual == 1 {
        return Ok(());
    }
    if actual == 0 {
        return Err(ToolError::Message(format!(
            "edit {display_path} failed: missing match: found 0 occurrence(s), expected 1"
        )));
    }
    let found = lines_holding(content, spans.iter().map(|span| span.start));
    Err(ToolError::Message(format!(
        "edit {display_path} failed: ambiguous match: found {actual} occurrence(s), expected 1: {found}"
    )))
}

fn replacement_spans(content: &str, old_string: &str) -> Vec<Range<usize>> {
    let normalized_content = normalize_newlines(content);
    let normalized_old = normalize_newlines(old_string);
    let normalized_spans: Vec<_> = normalized_content
        .match_indices(&normalized_old)
        .map(|(start, matched)| start..start + matched.len())
        .collect();
    let boundaries: Vec<_> = normalized_spans
        .iter()
        .flat_map(|span| [span.start, span.end])
        .collect();
    let source_offsets = source_offsets_for_normalized_boundaries(content, &boundaries);
    source_offsets
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[start, end]| start..end)
        .collect()
}

fn source_offsets_for_normalized_boundaries(source: &str, boundaries: &[usize]) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(boundaries.len());
    let mut boundary = 0;
    let mut normalized_offset = 0;
    let mut chars = source.char_indices().peekable();
    while let Some((source_start, ch)) = chars.next() {
        while boundaries.get(boundary) == Some(&normalized_offset) {
            offsets.push(source_start);
            boundary += 1;
        }

        let (source_end, normalized_len) = if ch == '\r' {
            if matches!(chars.peek(), Some((_, '\n'))) {
                chars.next();
                (source_start + 2, 1)
            } else {
                (source_start + 1, 1)
            }
        } else {
            (source_start + ch.len_utf8(), ch.len_utf8())
        };
        normalized_offset += normalized_len;
        while boundaries.get(boundary) == Some(&normalized_offset) {
            offsets.push(source_end);
            boundary += 1;
        }
    }
    while boundaries.get(boundary) == Some(&normalized_offset) {
        offsets.push(source.len());
        boundary += 1;
    }
    debug_assert_eq!(boundary, boundaries.len());
    offsets
}

/// `content` with `new_string` in place of each span, and where each went.
fn replace_spans(content: &str, spans: &[Range<usize>], new_string: &str) -> (String, Vec<Splice>) {
    let mut output = String::with_capacity(content.len());
    let mut splices = Vec::with_capacity(spans.len());
    let mut last = 0;
    for span in spans {
        output.push_str(&content[last..span.start]);
        let start = output.len();
        output.push_str(new_string);
        splices.push(Splice {
            old: span.clone(),
            new: start..output.len(),
        });
        last = span.end;
    }
    output.push_str(&content[last..]);
    (output, splices)
}

fn match_file_eol(content: &str, new_string: &str) -> String {
    let eol = preferred_line_ending(content);
    normalize_newlines(new_string).replace('\n', eol)
}
