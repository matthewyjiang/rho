//! Display evidence only: snapshots, provider envelopes and token accounting
//! never enter the retrieval index. Evidence is the display rows a load of a
//! session replays, along its active branch, so a match is always one a
//! client that opens the session can see. Anchors bind a saved row to its
//! evidence. The index keeps their words and not their text, which is read
//! from the transcript again.

use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::Path,
};

use rho_protocol::{MessageId, SearchLocation, ToolCallId};
use rho_providers::model::{ContentBlock, Message};
use rho_sdk::CancellationToken;
use rusqlite::{params, Connection, Transaction};
use sha2::{Digest, Sha256};

use super::{
    display_rows::DisplayRowFormat,
    loaded_history::projected,
    persistence::{discord_text, SessionEntry},
    search::TOOL_NAME,
    search_refresh::{end_queries, LONGEST},
    search_window::{window, Window, CLOSE, OPEN},
    tree::ProjectedMessage,
    tree_reader::with_tree_at,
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
    /// Where the row's line starts in the transcript ([`find_lines`]), or 0.
    pub line: u64,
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
}

/// How many bits of a rowid in the index count a session's messages; those
/// above are the session's number.
pub(super) const MESSAGE_BITS: u32 = 24;

/// Makes `evidence`, in transcript order, all the index holds of the session
/// of that number. A row stays while the next of `evidence` is the same, one
/// that isn't goes, and the rest is written after those that stayed. An anchor
/// tells whether a row differs: it hashes the text, and `at` and `saved_at`
/// follow from the saved rows up to it. So a build that computes those two
/// anew needs a new index.
pub(super) fn write(
    transaction: &Transaction<'_>,
    session: i64,
    evidence: &[Evidence],
) -> rusqlite::Result<()> {
    let mut next = session << MESSAGE_BITS;
    let last = next | ((1 << MESSAGE_BITS) - 1);
    let stored = transaction
        .prepare("select rowid,anchor from evidence where rowid between ?1 and ?2 order by rowid")?
        .query_map([next, last], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
    let mut kept = 0;
    let mut delete = transaction.prepare("delete from evidence where rowid=?1")?;
    for (rowid, anchor) in stored {
        if evidence.get(kept).is_some_and(|next| next.anchor == anchor) {
            kept += 1;
            next = rowid + 1;
        } else {
            delete.execute([rowid])?;
        }
    }
    let mut insert = transaction.prepare(
        "insert into evidence(rowid,text,anchor,at_kind,at_id,saved_at,line)
         values(?1,?2,?3,?4,?5,?6,?7)",
    )?;
    for (rowid, evidence) in (next..=last).zip(&evidence[kept..]) {
        let (at_kind, at_id) = evidence.at_columns();
        insert.execute(params![
            rowid,
            evidence.text,
            evidence.anchor,
            at_kind,
            at_id,
            evidence.saved_at,
            evidence.line
        ])?;
    }
    Ok(())
}

/// All evidence of the transcript at `path`, as it is now.
pub(super) fn read(path: &Path) -> anyhow::Result<Vec<Evidence>> {
    let rows = with_tree_at(path, super::tree::SessionTree::active_display_plan)?
        .settled()?
        .rows;
    let locations = vec![None; rows.len()];
    Ok(extract(&rows, locations))
}

/// The messages that the index holds at `rowids`, in that order, as the
/// transcript at `path` has them. One that is no longer there is left out, as
/// are all while it doesn't read: the next refresh finds that too.
pub(super) fn matched(
    connection: &Connection,
    path: &Path,
    rowids: [Option<i64>; 2],
) -> rusqlite::Result<Vec<Evidence>> {
    let mut found = Vec::new();
    for rowid in rowids.into_iter().flatten() {
        // The older index knows no lines, so the search for one starts at 0.
        let source = match rowid {
            ..0 => "0 from older.evidence",
            0.. => "line from evidence",
        };
        let stored = format!("select anchor,at_kind,at_id,{source} where rowid=?1");
        let stored = connection.query_row(&stored, [rowid.abs()], |row| {
            let id: Option<String> = row.get(2)?;
            let at = match (row.get_ref(1)?.as_str_or_null()?, id) {
                (Some("message"), Some(id)) => Some(SearchLocation::Message {
                    id: MessageId::new(id),
                }),
                (Some("tool_call"), Some(id)) => Some(SearchLocation::ToolCall {
                    id: ToolCallId::new(id),
                }),
                _ => None,
            };
            Ok((row.get(0)?, at, row.get(3)?))
        })?;
        let (anchor, at, line): (String, _, u64) = stored;
        let mut saved = line_at(path, &anchor, line).ok().flatten();
        // An older rho saved some messages in another shape than a load shows.
        if saved.is_none() {
            let all = read(path).unwrap_or_default();
            saved = all.into_iter().find(|message| message.anchor == anchor);
        }
        found.extend(saved.map(|saved| Evidence { at, ..saved }));
    }
    Ok(found)
}

/// Whether `line` of a transcript saves the row of `anchor`.
fn is_line_of(line: &[u8], anchor: &str) -> bool {
    let node = anchor.split(':').next().unwrap_or_default();
    line.strip_prefix(br#"{"type":"node","id":""#)
        .and_then(|rest| rest.strip_prefix(node.as_bytes()))
        .is_some_and(|rest| rest.starts_with(b"\""))
}

/// Notes where the line of each of `evidence` starts in the transcript at
/// `path`, in whose order it is.
pub(super) fn find_lines(path: &Path, evidence: &mut [Evidence]) -> std::io::Result<()> {
    let mut lines = BufReader::new(File::open(path)?).split(b'\n');
    let mut evidence = evidence.iter_mut().peekable();
    let mut start = 0;
    while let (Some(_), Some(line)) = (evidence.peek(), lines.next()) {
        let line = line?;
        while let Some(said) = evidence.next_if(|said| is_line_of(&line, &said.anchor)) {
            said.line = start;
        }
        start += line.len() as u64 + 1;
    }
    Ok(())
}

/// The message of `anchor` in the transcript at `path`, whose line started at
/// `at`. Parses that line only, as a long transcript takes far longer to load.
fn line_at(path: &Path, anchor: &str, at: u64) -> anyhow::Result<Option<Evidence>> {
    /// How far a header written anew may have moved the line forward.
    const MOVED: u64 = 64 * 1024;
    let mut reader = BufReader::new(File::open(path)?);
    let mut header = String::new();
    reader.read_line(&mut header)?;
    reader.seek(SeekFrom::Start(at.saturating_sub(MOVED)))?;
    let mut lines = reader.split(b'\n').map_while(Result::ok);
    let line = lines
        .find(|line| is_line_of(line, anchor))
        .unwrap_or_default();
    let entries = (
        serde_json::from_str(&header)?,
        serde_json::from_slice(&line)?,
    );
    let (SessionEntry::Session { version, .. }, SessionEntry::Node { node }) = entries else {
        return Ok(None);
    };
    let rows = projected(&node.resolve_display(DisplayRowFormat::for_version(version))?);
    let locations = vec![None; rows.len()];
    let mut said = extract(&rows, locations).into_iter();
    Ok(said.find(|said| said.anchor == anchor))
}

/// The words of some messages with their text, in memory: a table `evidence`
/// as the index's, by place among them.
pub(super) struct Texts(pub Connection);

impl Texts {
    /// This and its queries end as those of the index do.
    pub fn of(messages: &[Evidence], cancellation: &CancellationToken) -> rusqlite::Result<Self> {
        let mut connection = Connection::open_in_memory()?;
        end_queries(&mut connection, LONGEST, cancellation)?;
        let transaction = connection.transaction()?;
        transaction.execute_batch(
            "create virtual table evidence using fts5(
                 text, saved_at unindexed, tokenize='porter unicode61');",
        )?;
        let mut insert =
            transaction.prepare("insert into evidence(rowid,text,saved_at) values(?1,?2,?3)")?;
        for (place, message) in messages.iter().enumerate() {
            insert.execute(params![place, message.text, message.saved_at])?;
        }
        drop(insert);
        transaction.commit()?;
        Ok(Self(connection))
    }

    /// The part of the message at `place` to show for `query`.
    pub fn window(&self, place: usize, query: &str) -> rusqlite::Result<Window> {
        self.0.query_row(
            "select text,highlight(evidence,0,char(30),char(31)) from evidence
             where rowid=?1 and evidence match ?2",
            params![place, query],
            |row| Ok(window(row.get_ref(0)?.as_str()?, row.get_ref(1)?.as_str()?)),
        )
    }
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
                line: 0,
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

#[cfg(test)]
#[path = "search_evidence_tests.rs"]
mod tests;
