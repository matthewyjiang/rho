//! Result cards for `grep` and `glob`.

use rho_protocol::display::{ToolBody, ToolCard, ToolCardStatus, ToolFact};

use super::{push_error_output, split_body_lines, start_card, string_arg};
use crate::app::interactive_presenter::{ToolKind, ToolView};

pub(super) fn search_result_card(
    view: &ToolView,
    content: &str,
    ok: bool,
    cwd: &std::path::Path,
) -> ToolCard {
    let mut card = start_card(view, cwd);
    card.status = ToolCardStatus::from_finished(ok);
    if !ok {
        push_error_output(&mut card, content);
        return card;
    }
    if let Some(count) = result_count(content) {
        card.push_fact(count);
    }
    let lines = split_body_lines(content);
    // Grep content bodies paint language + match overlay from this pattern,
    // using the same literal/case semantics as the grep tool request.
    let pattern = if view.kind == ToolKind::Grep {
        string_arg(&view.arguments, "pattern").filter(|pattern| !pattern.is_empty())
    } else {
        None
    };
    let flag = |name: &str| view.arguments.get(name).and_then(|value| value.as_bool());
    card.body = match pattern {
        Some(pattern) => ToolBody::Search {
            pattern,
            literal: flag("literal").unwrap_or(false),
            case_sensitive: flag("case_sensitive").unwrap_or(true),
            lines,
        },
        None => ToolBody::Lines(lines),
    };
    card
}

/// What a search found, read from the summary the tool ends its text with.
/// The rows above it can't be counted: they mix matches with paths and
/// notes, and a path may hold a `:`. Output cut at its size limit has lost
/// the summary, so its card gives no count.
fn result_count(content: &str) -> Option<ToolFact> {
    if content.starts_with("no matches for '") {
        return Some(count(0, "match", "matches", /*detail*/ None));
    }
    if content.starts_with("no files matching '") {
        return Some(count(0, "file", "files", /*detail*/ None));
    }
    let summary = content.trim_end().lines().next_back()?;
    let words: Vec<&str> = summary.split(' ').collect();
    let (matches, files, shown) = match words[..] {
        [found, "files", ..] => {
            return Some(count(
                found.parse().ok()?,
                "file",
                "files",
                /*detail*/ None,
            ));
        }
        [found, "matches", "in", files, "files", ..] => (found, files, None),
        [shown, "matches", "shown", total, "total)", "in", files, "files", ..] => {
            (total.strip_prefix('(')?, files, Some(shown))
        }
        _ => return None,
    };
    let files: u64 = files.parse().ok()?;
    let mut detail = format!("in {files} {}", if files == 1 { "file" } else { "files" });
    if let Some(shown) = shown {
        detail.push_str(&format!(" · {shown} shown"));
    }
    Some(count(
        matches.parse().ok()?,
        "match",
        "matches",
        Some(detail),
    ))
}

fn count(value: u64, one: &str, many: &str, detail: Option<String>) -> ToolFact {
    ToolFact::Count {
        label: if value == 1 { one } else { many }.into(),
        value,
        detail,
    }
}

#[cfg(test)]
#[path = "interactive_presenter_search_tests.rs"]
mod tests;
