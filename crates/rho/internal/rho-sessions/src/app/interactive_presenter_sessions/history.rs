//! Cards for the calls that read saved history: `search`, `read` (with an
//! `anchor`), and `recall`. Their results are `session::search` and
//! `session::recall` JSON.

use rho_protocol::display::{ToolCard, ToolCardStatus, ToolFact, ToolFamily, ToolHeader};
use serde::Deserialize;
use serde_json::Value;

use super::{body, result, short_id, string_arg, Verb};
use crate::{
    presentation::{label::plural, tool_output::strip_escapes},
    tools::session_call::HistoryAction as Action,
};

fn verb(action: Action) -> Verb {
    match action {
        Action::Search => Verb::new("searching", "searched"),
        Action::Read => Verb::new("reading", "read"),
        Action::Recall => Verb::new("recalling", "recalled"),
    }
}

/// The header before the result: a read's arguments name a search handle,
/// not the session, so it names history alone.
pub(super) fn preview_header(
    action: Action,
    arguments: &Value,
    status: ToolCardStatus,
) -> ToolHeader {
    let target = match action {
        Action::Search => string_arg(arguments, "query").map(|query| format!("{query:?}")),
        Action::Read => None,
        Action::Recall => string_arg(arguments, "recall_id"),
    };
    verb(action).header(status, target.unwrap_or_else(|| "history".to_owned()))
}

/// The card of a call that succeeded with `content`, if it reads as the
/// action's result.
pub(super) fn finished_card(action: Action, arguments: &Value, content: &str) -> Option<ToolCard> {
    let status = ToolCardStatus::Ok;
    let mut lines = Vec::new();
    let (header, summary, index) = match action {
        Action::Search => {
            let (summary, index) = search_receipt(result(content)?, &mut lines);
            (preview_header(action, arguments, status), summary, index)
        }
        Action::Read => {
            let read: ReadResult = result(content)?;
            let target = read.id.as_deref().map_or_else(
                || "history".to_owned(),
                |id| format!("history {}", short_id(id)),
            );
            let header = verb(action).header(status, target);
            let excerpt = read.excerpt;
            let mut summary = format!(
                "{} · chars {}–{} of {}",
                excerpt.role, excerpt.start, excerpt.end, excerpt.total_chars
            );
            if read.next_start.is_some() {
                summary.push_str(" · more available");
            }
            if excerpt.omitted_blocks > 0 {
                summary.push_str(&format!(" · {} blocks omitted", excerpt.omitted_blocks));
            }
            lines.push(match &read.id {
                Some(id) => format!("session: {id}"),
                None => format!("handle: {}", read.session),
            });
            lines.push(format!("anchor: {}", excerpt.anchor));
            lines.push(String::new());
            lines.extend(strip_escapes(&excerpt.text).lines().map(str::to_owned));
            if let Some(start) = read.next_start {
                lines.push(format!("passage continues at char {start}"));
            }
            if let Some(anchor) = read.next_anchor {
                lines.push(format!("next anchor: {anchor}"));
            }
            if let Some(anchor) = read.previous_anchor {
                lines.push(format!("previous anchor: {anchor}"));
            }
            (header, summary, Some(read.index))
        }
        Action::Recall => {
            let recall: RecallResult = result(content)?;
            let header = verb(action).header(status, recall.recall_id);
            let mut summary = format!(
                "chars {}–{} of {}",
                recall.start, recall.end, recall.total_chars
            );
            if recall.next_start.is_some() {
                summary.push_str(" · more available");
            }
            if !recall.ok {
                summary.push_str(" · the original call failed");
            }
            lines.extend(strip_escapes(&recall.text).lines().map(str::to_owned));
            (header, summary, None)
        }
    };
    let mut card = ToolCard::new(status, ToolFamily::Default, header);
    card.push_fact(ToolFact::Meta { text: summary });
    if let Some(index) = index.filter(|index| index.skipped_files > 0 || index.omitted_records > 0)
    {
        card.push_fact(ToolFact::Meta {
            text: format!(
                "index omissions: {} files skipped · {} records omitted",
                index.skipped_files, index.omitted_records
            ),
        });
    }
    card.body = body(lines);
    Some(card)
}

/// Builds the receipt summary and fills the expanded body for one search page.
fn search_receipt(page: SearchResult, lines: &mut Vec<String>) -> (String, Option<IndexReport>) {
    let mut body = Vec::new();
    let (count, total, noun) = match page.listing {
        SearchListing::Sessions {
            total_sessions,
            sessions,
        } => {
            let count = sessions.len();
            for group in sessions {
                body.push(String::new());
                body.push(format!("session {} · {}", group.id, group.workspace));
                body.push(format!("handle: {}", group.session));
                body.push(format!(
                    "{} matching",
                    plural(group.matching_messages, "message")
                ));
                for excerpt in group.excerpts {
                    push_excerpt(&mut body, excerpt);
                }
                if group.omitted_matches > 0 {
                    body.push(format!(
                        "{} more matching messages not included",
                        group.omitted_matches
                    ));
                }
            }
            (count, total_sessions, "matching session")
        }
        SearchListing::Matches {
            session,
            total_matches,
            matches,
        } => {
            let count = matches.len();
            if let Some(session) = session {
                body.push(String::new());
                body.push(format!("handle: {session}"));
            }
            for excerpt in matches {
                push_excerpt(&mut body, excerpt);
            }
            (count, total_matches, "matching message")
        }
    };
    let found = plural(total, noun);
    let mut summary = if total == 0 {
        format!("no {noun}s · {}", page.scope)
    } else if count == total {
        format!("{found} · {}", page.scope)
    } else {
        format!("{count} of {found} · {}", page.scope)
    };
    if !page.not_searched.is_empty() {
        let machines = plural(page.not_searched.len(), "machine");
        summary.push_str(&format!(" · {machines} not searched"));
    }
    lines.extend(page.not_searched);
    lines.extend(page.still_indexing);
    if let Some(offset) = page.next_offset {
        summary.push_str(" · more results available");
        lines.push(format!("next search offset: {offset}"));
    }
    if let Some(budget) = page.output_budget_bytes {
        summary.push_str(&format!(" · output limited to {budget} bytes"));
    }
    // Blank lines separate sections, so none leads an otherwise empty body.
    let skip = usize::from(lines.is_empty() && body.first().is_some_and(String::is_empty));
    lines.extend(body.into_iter().skip(skip));
    (summary, Some(page.index))
}

fn push_excerpt(lines: &mut Vec<String>, excerpt: Excerpt) {
    lines.push(String::new());
    lines.push(format!(
        "{} · {} · chars {}–{} of {}",
        excerpt.role, excerpt.anchor, excerpt.start, excerpt.end, excerpt.total_chars
    ));
    lines.extend(strip_escapes(&excerpt.text).lines().map(str::to_owned));
    if excerpt.omitted_blocks > 0 {
        lines.push(format!("{} blocks omitted", excerpt.omitted_blocks));
    }
}

#[derive(Deserialize)]
struct SearchResult {
    index: IndexReport,
    scope: String,
    next_offset: Option<usize>,
    output_budget_bytes: Option<usize>,
    /// The linked machines whose hits it lacks, all or some, a sentence each.
    #[serde(default)]
    not_searched: Vec<String>,
    #[serde(default)]
    still_indexing: Vec<String>,
    #[serde(flatten)]
    listing: SearchListing,
}

/// Prior-session scopes list session groups; scope `current` lists messages.
#[derive(Deserialize)]
#[serde(untagged)]
enum SearchListing {
    Sessions {
        total_sessions: usize,
        sessions: Vec<SessionGroup>,
    },
    Matches {
        session: Option<String>,
        total_matches: usize,
        matches: Vec<Excerpt>,
    },
}

#[derive(Deserialize)]
struct SessionGroup {
    session: String,
    id: String,
    workspace: String,
    matching_messages: usize,
    excerpts: Vec<Excerpt>,
    omitted_matches: usize,
}

#[derive(Deserialize)]
struct Excerpt {
    anchor: String,
    role: String,
    start: usize,
    end: usize,
    total_chars: usize,
    text: String,
    omitted_blocks: usize,
}

/// A history read: its `session` is the search handle it took, its `id`
/// the session's own, which a result saved before reads named it lacks.
#[derive(Deserialize)]
struct ReadResult {
    index: IndexReport,
    session: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(flatten)]
    excerpt: Excerpt,
    next_start: Option<usize>,
    next_anchor: Option<String>,
    previous_anchor: Option<String>,
}

#[derive(Deserialize)]
struct RecallResult {
    recall_id: String,
    ok: bool,
    text: String,
    start: usize,
    end: usize,
    total_chars: usize,
    next_start: Option<usize>,
}

/// Keep incomplete-index notices visible, but omit routine cache statistics.
#[derive(Deserialize)]
struct IndexReport {
    skipped_files: usize,
    omitted_records: usize,
}
