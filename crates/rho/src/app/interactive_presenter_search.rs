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
