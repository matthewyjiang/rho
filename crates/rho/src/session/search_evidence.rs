//! Display evidence only: snapshots, provider envelopes and token accounting
//! never enter the retrieval index. Evidence is the display rows a load of a
//! session replays, along its active branch, so a match is always one a
//! client that opens the session can see. Anchors bind a saved row to its
//! evidence.

use std::collections::HashSet;

use rho_protocol::SearchLocation;
use rho_providers::model::{ContentBlock, Message};
use rusqlite::{params, Row, Transaction};
use sha2::{Digest, Sha256};

use super::{
    persistence::discord_text,
    search::TOOL_NAME,
    search_window::{CLOSE, OPEN},
    tree::ProjectedMessage,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Evidence {
    pub anchor: String,
    pub role: &'static str,
    pub text: String,
    pub omitted_blocks: usize,
    /// Where an attach's replay shows the row.
    pub at: Option<SearchLocation>,
    /// When the row was saved, in unix seconds.
    pub saved_at: Option<u64>,
}

impl Evidence {
    /// Appends preserve anchors; replacement evidence at the same row does
    /// not. Hash field boundaries explicitly, including a fixed-width count.
    fn anchor(position: String, role: &str, text: &str, omitted_blocks: usize) -> String {
        let mut digest = Sha256::new();
        digest.update(role.as_bytes());
        digest.update([0]);
        digest.update(text.as_bytes());
        digest.update((omitted_blocks as u64).to_le_bytes());
        format!("{position}:{}", hex::encode(digest.finalize()))
    }

    /// `at` as the index's `at_kind` and `at_id` columns hold it.
    fn at_columns(&self) -> (Option<&'static str>, Option<&str>) {
        match &self.at {
            Some(SearchLocation::Message { id }) => (Some("message"), Some(id.as_str())),
            Some(SearchLocation::ToolCall { id }) => (Some("tool_call"), Some(id.as_str())),
            Some(_) | None => (None, None),
        }
    }

    /// Whether `row`, a [`write`] select's, holds this evidence.
    fn is_stored_as(&self, row: &Row<'_>) -> rusqlite::Result<bool> {
        let (at_kind, at_id) = self.at_columns();
        Ok(row.get_ref("anchor")?.as_str()? == self.anchor
            && row.get_ref("role")?.as_str()? == self.role
            && row.get_ref("text")?.as_str()? == self.text
            && row.get::<_, usize>("omitted")? == self.omitted_blocks
            && row.get_ref("at_kind")?.as_str_or_null()? == at_kind
            && row.get_ref("at_id")?.as_str_or_null()? == at_id
            && row.get::<_, Option<u64>>("saved_at")? == self.saved_at)
    }
}

/// Makes `evidence`, in transcript order, all the index holds of `session`.
///
/// Rows are read in rowid order, so rowids must follow transcript order: the
/// rows before the first that differs stay, and every one after it is
/// written again, never patched in place.
pub(super) fn write(
    transaction: &Transaction<'_>,
    session: &str,
    evidence: &[Evidence],
) -> rusqlite::Result<()> {
    let mut kept = 0;
    let mut differs_from: Option<i64> = None;
    {
        let mut stored = transaction.prepare(
            "select rowid,anchor,role,text,omitted,at_kind,at_id,saved_at
             from evidence where session=?1 order by rowid",
        )?;
        let mut rows = stored.query([session])?;
        while let Some(row) = rows.next()? {
            let same = match evidence.get(kept) {
                Some(evidence) => evidence.is_stored_as(row)?,
                None => false,
            };
            if !same {
                differs_from = Some(row.get(0)?);
                break;
            }
            kept += 1;
        }
    }
    if let Some(rowid) = differs_from {
        transaction.execute(
            "delete from evidence where session=?1 and rowid>=?2",
            params![session, rowid],
        )?;
    }
    let mut insert = transaction.prepare(
        "insert into evidence(session,anchor,role,text,omitted,at_kind,at_id,saved_at)
         values(?1,?2,?3,?4,?5,?6,?7,?8)",
    )?;
    for evidence in &evidence[kept..] {
        let (at_kind, at_id) = evidence.at_columns();
        insert.execute(params![
            session,
            evidence.anchor,
            evidence.role,
            evidence.text,
            evidence.omitted_blocks,
            at_kind,
            at_id,
            evidence.saved_at,
        ])?;
    }
    Ok(())
}

/// The evidence of `rows`, a session's display rows as a load replays them,
/// each with where replay shows it: `locations`, one per row. Rows the load
/// added, which no saved row holds, are left out. The sessions tool's calls
/// and results only echo queries and other evidence, so they are dropped
/// too.
pub(super) fn extract(
    rows: &[ProjectedMessage],
    locations: Vec<Option<SearchLocation>>,
) -> Vec<Evidence> {
    debug_assert_eq!(rows.len(), locations.len());
    let mut sessions_calls = HashSet::new();
    rows.iter()
        .zip(locations)
        .filter_map(|(row, at)| {
            let origin = row.origin.as_ref()?;
            let (role, text, omitted_blocks) = match discord_text(row.message_origin.as_ref()) {
                Some(said) => ("user", said, 0),
                None => row_text(&row.message, &mut sessions_calls)?,
            };
            // Excerpts find matches by the markers `highlight()` puts around
            // them (`search_window`), which a matched phrase could otherwise
            // hold as text. Invisible control characters, shown as spaces.
            let text = text.replace([OPEN, CLOSE], " ");
            Some(Evidence {
                anchor: Evidence::anchor(
                    format!("{}:{}", origin.node, origin.row),
                    role,
                    &text,
                    omitted_blocks,
                ),
                role,
                text,
                omitted_blocks,
                at,
                saved_at: row.saved_at.map(|millis| millis / 1000),
            })
        })
        .collect()
}

/// A message's role, searchable text and how many blocks it has that are
/// not text, or `None` when it holds no evidence. Remembers the ids whose
/// latest call is the sessions tool's in `sessions_calls`, to drop their
/// later results. An aborted reply's partial calls are left out: replay
/// shows only its content.
fn row_text(
    message: &Message,
    sessions_calls: &mut HashSet<String>,
) -> Option<(&'static str, String, usize)> {
    let (role, blocks) = match message {
        Message::ToolResult(result) => {
            if sessions_calls.contains(&result.id) {
                return None;
            }
            let role = if result.is_failure() {
                "tool_error"
            } else {
                "tool_result"
            };
            return Some((role, result.content.clone(), 0));
        }
        Message::User(blocks) | Message::BoundaryInput(blocks) => ("user", &blocks[..]),
        Message::Assistant(blocks) => ("assistant", &blocks[..]),
        Message::EnrichedAssistant(message) => ("assistant", &message.content[..]),
        Message::AbortedAssistant(message) => ("assistant_aborted", &message.content[..]),
        // Display rows of these hold no conversation text: cards, notices
        // and model-only entries.
        Message::System(_)
        | Message::CompactionSummary(_)
        | Message::ModelContext(_)
        | Message::ReasoningShift(_) => return None,
    };
    let mut parts = Vec::new();
    let mut omitted_blocks = 0;
    for block in blocks {
        match block {
            ContentBlock::Text(text) => parts.push(text.clone()),
            ContentBlock::ToolCall(call) if call.name == TOOL_NAME => {
                sessions_calls.insert(call.id.clone());
            }
            ContentBlock::ToolCall(call) => {
                // Replay supports a reused id: its results are this call's.
                sessions_calls.remove(&call.id);
                parts.push(format!("tool_call {} {}", call.name, call.arguments));
            }
            // Image bytes are not textual evidence. Reads report omissions.
            ContentBlock::Image(_) => omitted_blocks += 1,
        }
    }
    // A message holding only a `sessions` call has no evidence left.
    if parts.is_empty() && omitted_blocks == 0 {
        return None;
    }
    Some((role, parts.join("\n"), omitted_blocks))
}
