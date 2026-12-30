//! Result cards for `grep` and `glob`.

use rho_protocol::display::{ToolBody, ToolCard, ToolCardStatus, ToolFact};
use rho_tools::{parse_search_summary, SearchSummary};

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
    let mut lines = split_body_lines(content);
    match result_count(content) {
        // Without matches the text is the summary alone. The count says it,
        // unless it ends in why the search stopped early.
        Some(ToolFact::Count { value: 0, .. }) if content.trim_end().ends_with(')') => {
            card.push_fact(ToolFact::Meta {
                text: std::mem::take(&mut lines).join(" "),
            });
        }
        Some(count @ ToolFact::Count { value: 0, .. }) => {
            lines.clear();
            card.push_fact(count);
        }
        Some(count) => {
            card.push_fact(count);
            if let Some(text) = take_summary(&mut lines) {
                card.push_fact(ToolFact::Meta { text });
            }
        }
        None => {}
    }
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

/// Takes the summary, which the card's count says already, from the end of
/// `lines`, and returns what else it says: why the search stopped early.
fn take_summary(lines: &mut Vec<String>) -> Option<String> {
    let trim = |lines: &mut Vec<String>| {
        while lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
    };
    trim(lines);
    let summary = lines.pop()?;
    trim(lines);
    let (_, rest) = summary.split_once(" files")?;
    let rest = rest.trim();
    let reasons = rest
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or(rest);
    (!reasons.is_empty()).then(|| reasons.to_owned())
}

/// The count the tool gave; none when its output was cut before it.
fn result_count(content: &str) -> Option<ToolFact> {
    Some(match parse_search_summary(content)? {
        SearchSummary::Files(files) => count(files, "file", "files", /*detail*/ None),
        SearchSummary::Matches { found: 0, .. } => {
            count(0, "match", "matches", /*detail*/ None)
        }
        SearchSummary::Matches {
            found,
            shown,
            files,
        } => {
            let mut detail = format!("in {files} {}", if files == 1 { "file" } else { "files" });
            if shown < found {
                detail.push_str(&format!(" · {shown} shown"));
            }
            count(found, "match", "matches", Some(detail))
        }
    })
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
