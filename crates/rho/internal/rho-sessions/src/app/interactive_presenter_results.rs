//! Result-side ToolCard builders for interactive tool presentation.

use crate::presentation::tool_output::{stream_lines, strip_escapes};
use rho_other_agents::presentation::diff::{
    compact_diff_rows, compact_diff_rows_from_card_files, parse_unified_diff, DiffCardChange,
    DiffCardFile,
};
use rho_protocol::display::{
    DiffRow, DiffRowKind, ToolBody, ToolCard, ToolCardStatus, ToolFact, ToolFamily, ToolHeader,
};
use rho_tools::parse_shell_content;

use super::super::{ToolKind, ToolView};
use super::{
    display_path, draft_card, edit_paths, first_url, metadata_paths, quoted, search_terms,
    string_arg, truncate,
};
use crate::tools::mcp::exported_name::McpToolIdentity;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EmptyDiffState {
    Silent,
    NoChanges,
}

pub(super) fn shell_card(
    prompt: &str,
    arguments: &serde_json::Value,
    status: ToolCardStatus,
) -> ToolCard {
    let command = string_arg(arguments, "command").filter(|command| !command.trim().is_empty());
    let mut card = draft_card(
        status,
        ToolFamily::FileCommand,
        ToolHeader::shell(prompt, command),
    );
    push_shell_timeout_fact(&mut card, arguments);
    card
}

pub(super) fn shell_result_card(
    prompt: &str,
    arguments: &serde_json::Value,
    content: &str,
    status: ToolCardStatus,
) -> ToolCard {
    let command = string_arg(arguments, "command").filter(|command| !command.trim().is_empty());
    let mut card = draft_card(
        status,
        ToolFamily::FileCommand,
        ToolHeader::shell(prompt, command),
    );
    push_shell_timeout_fact(&mut card, arguments);

    let parsed = parse_shell_content(content);
    let notice = parsed.notice.as_deref().map(str::trim);
    if let Some(notice) = notice.filter(|notice| !notice.is_empty()) {
        if status == ToolCardStatus::Error || notice.contains("timed out") {
            push_error_output(&mut card, notice);
        } else {
            card.push_fact(ToolFact::Meta {
                text: notice.to_owned(),
            });
        }
    }
    if parsed.running && status == ToolCardStatus::Ok {
        // Words that stay true once the command ended too.
        let seconds = parsed.duration_ms.unwrap_or_default() / 1000;
        let (value, label) = match seconds {
            seconds if seconds > 0 && seconds % 60 == 0 => (seconds / 60, "min"),
            seconds => (seconds, "s"),
        };
        card.push_fact(ToolFact::Count {
            value,
            label: label.into(),
            detail: Some("then in background".into()),
        });
    } else if let Some(code) = parsed.exit_code {
        card.push_fact(ToolFact::Exit {
            code,
            duration_ms: parsed.duration_ms,
        });
    } else if let Some(status) = parsed.exit_status {
        let text = match parsed.duration_ms {
            Some(ms) => format!("exit {status} · {:.1}s", ms as f64 / 1000.0),
            None => format!("exit {status}"),
        };
        card.push_fact(ToolFact::Meta { text });
    } else if let Some(ms) = parsed.duration_ms {
        // Success omits `exit code: 0` on the wire; the card still shows timing.
        card.push_fact(ToolFact::Exit {
            code: 0,
            duration_ms: Some(ms),
        });
    }
    let lines = stream_lines(&parsed.stdout, &parsed.stderr);
    if !lines.is_empty() {
        card.body = ToolBody::Lines(lines);
    }
    card
}

pub(super) fn file_diff_card(
    view: &ToolView,
    content: &str,
    ok: bool,
    cwd: &std::path::Path,
) -> ToolCard {
    let status = ToolCardStatus::from_finished(ok);
    let paths = metadata_paths(view, cwd);
    let arg_paths = if let ToolKind::Edit(format) = view.kind {
        edit_paths(format, &view.arguments, cwd)
    } else {
        let path = display_path(&view.arguments, cwd);
        if path.is_empty() {
            Vec::new()
        } else {
            vec![path]
        }
    };
    let paths = if paths.is_empty() { arg_paths } else { paths };
    if ok {
        let diff = view.metadata.unified_diff().unwrap_or(content);
        let omitted_diff_notices = diff
            .lines()
            .map(str::trim_end)
            .filter(|line| line.starts_with("Diff omitted:"))
            .map(str::to_string)
            .collect::<Vec<_>>();
        let files = parse_unified_diff(diff)
            .into_iter()
            .map(DiffCardFile::from)
            .collect::<Vec<_>>();
        let has_no_changes =
            files.is_empty() && omitted_diff_notices.is_empty() && diff_reports_no_changes(diff);
        let mut card = diff_card(
            status,
            view.name.as_str(),
            paths,
            files,
            if has_no_changes {
                EmptyDiffState::NoChanges
            } else {
                EmptyDiffState::Silent
            },
            /*truncated*/ false,
        );
        for text in omitted_diff_notices {
            card.push_fact(ToolFact::Meta { text });
        }
        return card;
    }

    let mut card = diff_card(
        status,
        view.name.as_str(),
        paths,
        Vec::new(),
        EmptyDiffState::Silent,
        /*truncated*/ false,
    );
    if !content.trim().is_empty() {
        push_error_output(&mut card, content);
    }
    card
}

fn diff_reports_no_changes(diff: &str) -> bool {
    diff.lines().any(|line| line.trim_end() == "No changes.")
}

pub(super) fn diff_card(
    status: ToolCardStatus,
    name: &str,
    fallback_paths: Vec<String>,
    files: Vec<DiffCardFile>,
    empty_state: EmptyDiffState,
    truncated: bool,
) -> ToolCard {
    // Prefer paths from parsed content so deleted files keep their old path and
    // multi-file bodies get headings even when metadata is thin.
    let mut header_paths = files
        .iter()
        .map(DiffCardFile::display_path)
        .collect::<Vec<_>>();
    for path in fallback_paths {
        if !header_paths.contains(&path) {
            header_paths.push(path);
        }
    }
    let primary = match header_paths.as_slice() {
        [] => None,
        [path] => Some(path.clone()),
        paths => Some(format!("{} files", paths.len())),
    };
    let mut card = draft_card(
        status,
        ToolFamily::FileDiff,
        ToolHeader::call(name, primary),
    );
    if files.is_empty() {
        if empty_state == EmptyDiffState::NoChanges && !header_paths.is_empty() {
            card.push_fact(ToolFact::Meta {
                text: "no changes".into(),
            });
        }
        if truncated {
            card.body = ToolBody::Diff(vec![DiffRow::new(
                DiffRowKind::Skip,
                None,
                "⋯ more changes",
            )]);
        }
        return card;
    }

    // Path appears once: a header that only counts the files leaves path and
    // counts to File section rows, even when one file alone has lines to show;
    // a header that names its file needs only a DiffStat of counts.
    let include_file_headers = header_paths.len() > 1;
    for file in &files {
        match file.change {
            DiffCardChange::Delete => {
                let text = if include_file_headers {
                    format!("delete {}", file.path)
                } else {
                    "delete".into()
                };
                card.push_fact(ToolFact::Meta { text });
            }
            DiffCardChange::Content => {
                // Multi-file: counts live on File section rows (see body below).
                if include_file_headers {
                    continue;
                }
                if let Some((added, removed)) = file.stats {
                    card.push_fact(ToolFact::DiffStat {
                        added,
                        removed,
                        path: None,
                    });
                }
            }
        }
    }
    let mut rows = compact_diff_rows_from_card_files(&files, include_file_headers);
    if truncated {
        rows.push(DiffRow::new(DiffRowKind::Skip, None, "⋯ more changes"));
    }
    if !rows.is_empty() {
        card.body = ToolBody::Diff(rows);
    }
    card
}

/// Result card for the process tool. Compact snapshot text carries `command`
/// so start and poll cards share the same identity without call arguments.
pub(super) fn process_result_card(content: &str, status: ToolCardStatus) -> ToolCard {
    #[derive(serde::Deserialize)]
    struct StopReceipt {
        stop_requested: bool,
        process_id: String,
    }

    if let Ok(receipt) = serde_json::from_str::<StopReceipt>(content) {
        if receipt.stop_requested {
            let mut card = draft_card(
                status,
                ToolFamily::Default,
                ToolHeader::call("process", Some("stop".into())),
            );
            card.push_fact(ToolFact::Meta {
                text: format!("stop requested: {}", receipt.process_id),
            });
            return card;
        }
    }
    let Ok(snapshot) = serde_json::from_str::<crate::tools::process::Snapshot>(content) else {
        return compact_process_card(content, status);
    };

    let mut card = draft_card(
        status,
        ToolFamily::Default,
        ToolHeader::call("process", Some(process_state(snapshot.state).into())),
    );
    card.push_fact(ToolFact::Text {
        text: snapshot.command,
    });
    let mut meta = format!("{} · {:.1}s", snapshot.process_id, snapshot.runtime_seconds);
    if let Some(code) = snapshot.exit_code {
        meta.push_str(&format!(" · exit {code}"));
    }
    card.push_fact(ToolFact::Meta { text: meta });
    if snapshot.truncated {
        card.push_fact(ToolFact::Meta {
            text: format!(
                "output before cursor {} is no longer available",
                snapshot.first_cursor
            ),
        });
    }
    let mut body = Vec::new();
    for chunk in snapshot.chunks {
        let stream = match chunk.stream {
            crate::tools::process::Stream::Stdout => "stdout",
            crate::tools::process::Stream::Stderr => "stderr",
        };
        body.push(format!("{stream}:"));
        body.push(strip_escapes(&chunk.text).into_owned());
    }
    if snapshot.output_pending {
        card.push_fact(ToolFact::Meta {
            text: format!("more output available at cursor {}", snapshot.next_cursor),
        });
    }
    if let Some(detail) = snapshot.terminal_detail {
        card.push_fact(ToolFact::Meta {
            text: format!("detail: {detail}"),
        });
    }
    if !body.is_empty() {
        card.body = ToolBody::Lines(body);
    }
    card
}

/// Card for the compact text result. Identity is `command` from the snapshot
/// header; the process id and poll cursor stay in the model-facing text.
fn compact_process_card(content: &str, status: ToolCardStatus) -> ToolCard {
    let header = compact_header_block(content);
    if let Some(process_id) = header_value(header, "process_id") {
        if header.lines().any(|line| line == "stop requested") {
            let mut card = draft_card(
                status,
                ToolFamily::Default,
                ToolHeader::call("process", Some("stop".into())),
            );
            card.push_fact(ToolFact::Meta {
                text: format!("stop requested: {process_id}"),
            });
            if let Some(still_running) = header_value(header, "still running") {
                card.push_fact(ToolFact::Meta {
                    text: format!("still running {still_running}"),
                });
            }
            return card;
        }
        let state = header_value(header, "state");
        let mut card = draft_card(
            status,
            ToolFamily::Default,
            ToolHeader::call("process", state.clone()),
        );
        if let Some(command) = header_value(header, "command")
            .map(|value| crate::tools::process::decode_header_value(&value))
            .filter(|command| !command.trim().is_empty())
        {
            card.push_fact(ToolFact::Text { text: command });
        }
        // Humans need the command, how it ended, and what is left out.
        if let Some(code) = header_value(header, "exit") {
            card.push_fact(ToolFact::Meta {
                text: format!("exit {code}"),
            });
        }
        if let Some(signal) = header_value(header, "signal") {
            card.push_fact(ToolFact::Meta {
                text: format!("signal {signal}"),
            });
        }
        // Only a stop's answer has it.
        if let Some(elapsed) = header_value(header, "ran") {
            card.push_fact(ToolFact::Meta {
                text: format!("ran {elapsed}"),
            });
        }
        if header_value(header, "start left out").is_some() {
            card.push_fact(ToolFact::Meta {
                text: "start of the output left out".into(),
            });
        }
        if let Some(detail) = header_value(header, "detail") {
            card.push_fact(ToolFact::Meta {
                text: format!("detail: {detail}"),
            });
        }
        if header.lines().any(|line| line == "pending") {
            card.push_fact(ToolFact::Meta {
                text: "more output available".into(),
            });
        }
        let body = stream_body_lines(&strip_escapes(content));
        if !body.is_empty() {
            card.body = ToolBody::Lines(body);
        }
        return card;
    }
    let mut card = draft_card(
        status,
        ToolFamily::Default,
        ToolHeader::call("process", None),
    );
    if !content.trim().is_empty() {
        card.body = ToolBody::Lines(split_body_lines(&strip_escapes(content)));
    }
    card
}

fn header_value(content: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}: ");
    content.lines().find_map(|line| {
        line.strip_prefix(&prefix)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    })
}

fn compact_header_block(content: &str) -> &str {
    content
        .split_once("\n\n")
        .map_or(content, |(header, _)| header)
}

fn compact_web_search_summary(content: &str) -> Option<String> {
    let mut lines = content.lines();
    if !lines
        .next()
        .is_some_and(|line| line.starts_with("responseId: "))
    {
        return None;
    }
    let body = lines.collect::<Vec<_>>().join("\n");
    (!body.trim().is_empty()).then_some(body)
}

fn push_compact_fetch_fact(card: &mut ToolCard, content: &str) {
    if !content.starts_with("responseId: ") {
        card.push_fact(ToolFact::Meta {
            text: "finished".into(),
        });
        return;
    }
    let header = compact_header_block(content);
    let count = header_value(header, "items")
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);
    let truncated = header.lines().any(|line| line == "truncated");
    card.push_fact(ToolFact::Count {
        label: if count == 1 {
            "item".into()
        } else {
            "items".into()
        },
        value: count,
        detail: truncated.then(|| "truncated".into()),
    });
}

fn stream_body_lines(content: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut take = false;
    for line in content.lines() {
        if line == "stdout:" || line == "stderr:" {
            take = true;
            lines.push(line.to_string());
            continue;
        }
        if take {
            lines.push(line.to_string());
        }
    }
    lines
}

fn process_state(state: crate::tools::process::State) -> &'static str {
    use crate::tools::process::State;
    match state {
        State::Starting => "starting",
        State::Running => "running",
        State::Exited => "exited",
        State::Terminated => "terminated",
        State::TimedOut => "timed out",
        State::FailedToStart => "failed to start",
    }
}

pub(super) fn web_search_card(
    arguments: &serde_json::Value,
    content: &str,
    status: ToolCardStatus,
) -> ToolCard {
    let primary = search_terms(arguments);
    let mut card = draft_card(
        status,
        ToolFamily::Web,
        ToolHeader::call("web_search", primary),
    );
    if status == ToolCardStatus::Error {
        if !content.trim().is_empty() {
            push_error_output(&mut card, content);
        }
        return card;
    }
    let summary = serde_json::from_str::<serde_json::Value>(content)
        .ok()
        .and_then(|value| {
            value
                .get("answer")
                .and_then(|answer| answer.as_str())
                .map(str::to_string)
        })
        .or_else(|| compact_web_search_summary(content));
    match summary.as_deref() {
        Some(answer) if answer.starts_with("No configured search provider") => {
            card.push_fact(ToolFact::Meta {
                text: "no live results".into(),
            });
        }
        Some(answer) => {
            let count = answer
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count() as u64;
            card.push_fact(ToolFact::Count {
                label: if count == 1 {
                    "result".into()
                } else {
                    "results".into()
                },
                value: count,
                detail: Some("stored".into()),
            });
        }
        None => card.push_fact(ToolFact::Meta {
            text: "finished".into(),
        }),
    }
    card
}

pub(super) fn fetch_content_card(
    arguments: &serde_json::Value,
    content: &str,
    status: ToolCardStatus,
) -> ToolCard {
    let primary = first_url(arguments);
    let mut card = draft_card(
        status,
        ToolFamily::Web,
        ToolHeader::call("fetch_content", primary),
    );
    if status == ToolCardStatus::Error {
        if !content.trim().is_empty() {
            push_error_output(&mut card, content);
        }
        return card;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(content) else {
        push_compact_fetch_fact(&mut card, content);
        return card;
    };
    if let Some(count) = value.get("itemCount").and_then(|count| count.as_u64()) {
        let truncated = value
            .get("contentTruncated")
            .and_then(|flag| flag.as_bool())
            .unwrap_or(false);
        let detail = if truncated {
            Some("truncated".into())
        } else {
            None
        };
        card.push_fact(ToolFact::Count {
            label: if count == 1 {
                "item".into()
            } else {
                "items".into()
            },
            value: count,
            detail,
        });
        return card;
    }
    if let Some(items) = value.get("items").and_then(|items| items.as_array()) {
        card.push_fact(ToolFact::Count {
            label: if items.len() == 1 {
                "item".into()
            } else {
                "items".into()
            },
            value: items.len() as u64,
            detail: None,
        });
        return card;
    }
    if value.get("content").is_some() {
        let truncated = value
            .get("contentTruncated")
            .and_then(|flag| flag.as_bool())
            .unwrap_or(false);
        card.push_fact(ToolFact::Count {
            label: "item".into(),
            value: 1,
            detail: truncated.then(|| "truncated".into()),
        });
        return card;
    }
    card.push_fact(ToolFact::Meta {
        text: "finished".into(),
    });
    card
}

pub(super) fn get_search_content_card(content: &str, status: ToolCardStatus) -> ToolCard {
    let mut card = draft_card(
        status,
        ToolFamily::Web,
        ToolHeader::call("get_search_content", None),
    );
    if status == ToolCardStatus::Error {
        if !content.trim().is_empty() {
            push_error_output(&mut card, content);
        }
        return card;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(content) else {
        if let Some(label) = header_value(content, "title")
            .or_else(|| header_value(content, "url"))
            .or_else(|| header_value(content, "query"))
        {
            card.header = ToolHeader::call("get_search_content", Some(truncate(&label, 80)));
        }
        card.push_fact(ToolFact::Meta {
            text: "retrieved".into(),
        });
        return card;
    };
    if let Some(query) = value.get("query").and_then(|value| value.as_str()) {
        card.header = ToolHeader::call("get_search_content", Some(quoted(query, 80)));
        card.push_fact(ToolFact::Meta {
            text: "retrieved".into(),
        });
        return card;
    }
    let label = value
        .get("title")
        .and_then(|value| value.as_str())
        .or_else(|| value.get("url").and_then(|value| value.as_str()))
        .map(|value| truncate(value, 80))
        .unwrap_or_else(|| "stored content".into());
    card.header = ToolHeader::call("get_search_content", Some(label));
    card.push_fact(ToolFact::Meta {
        text: "retrieved".into(),
    });
    card
}

/// Running MCP card: remote tool verb, `mcp · server` provenance, remaining args.
pub(super) fn mcp_preview_card(
    identity: &McpToolIdentity,
    arguments: Option<&serde_json::Value>,
    status: ToolCardStatus,
) -> ToolCard {
    let (header, facts) = crate::tools::mcp::display::mcp_header_and_facts(identity, arguments);
    let mut card = draft_card(status, ToolFamily::Default, header);
    for fact in facts {
        card.push_fact(fact);
    }
    card
}

/// Finished MCP card: same header/facts as the running card, then result or error.
pub(super) fn mcp_result_card(
    identity: &McpToolIdentity,
    view: &ToolView,
    content: &str,
    status: ToolCardStatus,
) -> ToolCard {
    let mut card = mcp_preview_card(identity, Some(&view.arguments), status);
    if status == ToolCardStatus::Error {
        push_error_output(&mut card, content);
        return card;
    }
    let Some(value) = count_nonempty_lines(content) else {
        return card;
    };
    card.push_fact(ToolFact::Count {
        label: if value == 1 {
            "line".into()
        } else {
            "lines".into()
        },
        value,
        detail: None,
    });
    card.body = ToolBody::Lines(split_body_lines(content));
    card
}

pub(super) fn generic_card(view: &ToolView, content: &str, status: ToolCardStatus) -> ToolCard {
    let summary = view
        .metadata
        .command_summary_text()
        .filter(|summary| !summary.is_empty());
    let mut card = draft_card(
        status,
        ToolFamily::Default,
        ToolHeader::call(view.name.as_str(), summary.map(str::to_string)),
    );
    for path in view.metadata.affected_paths() {
        card.push_fact(ToolFact::Meta {
            text: path.display().to_string(),
        });
    }
    for url in view.metadata.urls() {
        card.push_fact(ToolFact::Meta { text: url.clone() });
    }
    if let Some(diff) = view.metadata.unified_diff() {
        let rows = compact_diff_rows(diff, true);
        if !rows.is_empty() {
            card.body = ToolBody::Diff(rows);
        }
    }
    if summary.is_none()
        && card.facts.is_empty()
        && card.body.is_empty()
        && view.arguments != serde_json::Value::Object(Default::default())
    {
        card.push_fact(ToolFact::Text {
            text: view.arguments.to_string(),
        });
    }
    if !content.trim().is_empty() {
        if status == ToolCardStatus::Error {
            push_error_output(&mut card, content);
        } else if card.body.is_empty() {
            card.body = ToolBody::Lines(split_body_lines(content));
        }
    }
    card
}

pub(in crate::app::interactive_presenter) fn push_error_output(card: &mut ToolCard, content: &str) {
    let lines = split_body_lines(content.trim());
    let Some(first) = lines.first() else {
        return;
    };
    let summary = truncate(first.trim(), 160);
    card.push_fact(ToolFact::Error {
        text: summary.clone(),
    });
    let detail = if summary == first.trim() {
        &lines[1..]
    } else {
        lines.as_slice()
    };
    if !detail.is_empty() {
        card.body = ToolBody::Lines(detail.to_vec());
    }
}

pub(in crate::app::interactive_presenter) fn split_body_lines(content: &str) -> Vec<String> {
    content.lines().map(str::to_string).collect()
}

pub(super) fn count_nonempty_lines(content: &str) -> Option<u64> {
    let count = content
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count() as u64;
    (count > 0).then_some(count)
}

/// Timeout budget fact for shell cards. While the call runs, the TUI adds a
/// live clock to it (`timeout none · 1.2s`); after that, a timeout that isn't
/// set says nothing.
fn push_shell_timeout_fact(card: &mut ToolCard, arguments: &serde_json::Value) {
    let seconds = arguments
        .get("timeout_seconds")
        .and_then(|value| value.as_u64());
    if seconds.is_some() || card.status == ToolCardStatus::Running {
        card.push_fact(ToolFact::Timeout { seconds });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: fetch card facts come from the header block, not the inlined body
    // Owner: pure unit (presenter)
    #[test]
    fn compact_fetch_reads_only_header_fields() {
        let id = "0123456789abcdef0123456789abcdef";
        let cases = [
            (
                format!("responseId: {id}\nurl: https://example.com\n\n1. first\n2. second"),
                1_u64,
                None,
            ),
            (
                format!("responseId: {id}\nitems: 2\n0. https://a.example\n1. https://b.example"),
                2,
                None,
            ),
            (
                format!("responseId: {id}\nurl: https://example.com\n\nitems: 7\ntruncated"),
                1,
                None,
            ),
            (
                format!("responseId: {id}\nurl: https://example.com\ntruncated\n\nbody"),
                1,
                Some("truncated".into()),
            ),
        ];
        for (content, value, detail) in cases {
            let mut card = draft_card(
                ToolCardStatus::Ok,
                ToolFamily::Web,
                ToolHeader::call("fetch_content", None),
            );
            push_compact_fetch_fact(&mut card, &content);
            let label = if value == 1 { "item" } else { "items" };
            assert_eq!(
                card.facts,
                vec![ToolFact::Count {
                    label: label.into(),
                    value,
                    detail,
                }],
                "{content}"
            );
        }
    }

    // Covers: process stdout must not spoof pending / exit / stop header facts
    // Owner: pure unit (presenter)
    #[test]
    fn compact_process_ignores_header_tokens_in_streams() {
        let card = compact_process_card(
            "process_id: proc-1\nstate: running\nnext: 2\n\nstdout:\npending\nexit: 1\nstop requested",
            ToolCardStatus::Ok,
        );
        assert_eq!(
            card.header,
            ToolHeader::call("process", Some("running".into()))
        );
        assert_eq!(card.facts, vec![]);
    }

    // Covers: compact snapshot cards show command and human facts from the
    // result text, for both start and later poll windows
    // Owner: pure unit (presenter)
    #[test]
    fn compact_process_shows_command_from_snapshot_text() {
        let cases = [
            (
                "process_id: proc-1\ncommand: cargo test\nstate: running\nnext: 0",
                vec![ToolFact::Text {
                    text: "cargo test".into(),
                }],
            ),
            (
                "process_id: proc-1\ncommand: cargo test\nstate: exited\nnext: 2\nexit: 2\npending",
                vec![
                    ToolFact::Text {
                        text: "cargo test".into(),
                    },
                    ToolFact::Meta {
                        text: "exit 2".into(),
                    },
                    ToolFact::Meta {
                        text: "more output available".into(),
                    },
                ],
            ),
            (
                "process_id: proc-1\nstop requested\nstill running: after 7s",
                vec![
                    ToolFact::Meta {
                        text: "stop requested: proc-1".into(),
                    },
                    ToolFact::Meta {
                        text: "still running after 7s".into(),
                    },
                ],
            ),
            (
                "process_id: proc-1\ncommand: npm start\nstate: terminated\nnext: 2\ndetail: left open\nran: 1m 05s\nsignal: 15\nstart left out: poll",
                vec![
                    ToolFact::Text {
                        text: "npm start".into(),
                    },
                    ToolFact::Meta {
                        text: "signal 15".into(),
                    },
                    ToolFact::Meta {
                        text: "ran 1m 05s".into(),
                    },
                    ToolFact::Meta {
                        text: "start of the output left out".into(),
                    },
                    ToolFact::Meta {
                        text: "detail: left open".into(),
                    },
                ],
            ),
            (
                "process_id: proc-1\ncommand: echo ok\\nexit: 9\nstate: running\nnext: 0",
                vec![ToolFact::Text {
                    text: "echo ok\nexit: 9".into(),
                }],
            ),
        ];
        for (content, facts) in cases {
            let card = process_result_card(content, ToolCardStatus::Ok);
            assert_eq!(card.facts, facts, "{content}");
        }
    }
}
