use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    MutexGuard,
};

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use super::id_match::{path_id, prefer_exact};
use super::lease::FollowingRows;
use super::persistence::{
    clamp_u64_to_i64, session_file_stats, session_id_from_path, summarize_session_file,
    workspace_key,
};
use super::{
    Arranged, Session, SessionEngine, SessionIndexRecord, SessionOrigin, SessionProvenance,
    SessionSummary, SessionTarget,
};

#[path = "index_connection.rs"]
mod connection;
pub(super) use connection::{database_path, open_index, open_index_to_read, sync_committed_writes};
use connection::{open_spelled, OpenIndex};
#[path = "index_list.rs"]
mod list;
pub(super) use list::{
    child_summaries, list_all_sessions, newest_rows, places, rows_of, summaries_matching_id_prefix,
    workplace, SessionPlace,
};
#[path = "index_paths.rs"]
mod paths;
pub(super) use paths::RootSpelling;
#[path = "index_reconcile.rs"]
mod reconcile;
pub(super) use reconcile::{fill, reconcile_all_workspaces, sync_workspace, IndexKey};
#[path = "index_saves.rs"]
mod saves;
use saves::SavedRow;
#[path = "index_schema.rs"]
mod schema;
use schema::migrate_index;
#[cfg(test)]
use schema::{migrate_index_with_hook, schema_parts, validate_index_columns, INDEX_SCHEMA_VERSION};

/// The binding already known to this daemon, without reconciliation, opening
/// SQLite, or choosing between two workspaces. The file must still prove it.
pub(super) struct TranscriptBinding {
    pub path: PathBuf,
    pub cwd: PathBuf,
    pub title: Option<String>,
}

pub(super) fn transcript_binding(
    root: &Path,
    id: &str,
) -> rusqlite::Result<Option<TranscriptBinding>> {
    let Some(index) = connection::cached_index(root) else {
        return Ok(None);
    };
    let db = index.db.lock().expect("session index connection poisoned");
    let mut query = db.prepare("SELECT path, cwd, title FROM sessions WHERE id = ?1 LIMIT 2")?;
    let mut rows = query.query([id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let path = PathBuf::from(row.get::<_, String>(0)?);
    let cwd = PathBuf::from(row.get::<_, String>(1)?);
    let title = row.get(2)?;
    if rows.next()?.is_some() {
        return Ok(None);
    }
    Ok(index.relative(&path).map(|relative| TranscriptBinding {
        path: root.join(relative),
        cwd,
        title,
    }))
}

pub(super) fn list_workspace_sessions(
    session_root: &Path,
    cwd: &Path,
) -> anyhow::Result<Vec<SessionSummary>> {
    sync_workspace(session_root, cwd)?;
    let index = open_spelled(session_root)?;
    let connection = index
        .reader
        .lock()
        .expect("session index connection poisoned");
    let workspace_key = workspace_key(cwd);
    let mut summaries = list::read_unsorted(
        &connection,
        &index.spelling,
        "where workspace_key = ?1",
        params![workspace_key],
    )?;
    drop(connection);
    list::sort_newest_first(&mut summaries);
    Ok(summaries)
}

pub(super) fn matching_session_paths(
    session_root: &Path,
    cwd: &Path,
    id_prefix: &str,
) -> anyhow::Result<Vec<PathBuf>> {
    let index = open_spelled(session_root)?;
    let connection = index.db.lock().expect("session index connection poisoned");
    let mut statement = connection.prepare(
        "select path
         from sessions
         where workspace_key = ?1 and substr(id, 1, length(?2)) = ?2
         order by id asc",
    )?;
    let rows = statement.query_map(params![workspace_key(cwd), id_prefix], |row| {
        let path: String = row.get(0)?;
        Ok(index.spelling.to_own(path))
    })?;
    let paths = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    let paths = still_saved(connection, paths, |path| path);
    Ok(prefer_exact(paths, id_prefix, |path| {
        session_id_from_path(path)
    }))
}

/// Matches the rows whose `id` starts with `?1`, through `sessions_id_idx`.
/// The range finds them in the index, and the `substr` keeps only true
/// prefixes; without the range, SQLite cannot use an index for the `substr`
/// and reads every row, title and messages too, for each lookup. The daemon
/// looks a saved session's workspace up this way for every request about a
/// session it has not loaded, as each row of a client's pull request list.
/// The range holds every id that starts with `?1` and goes on with a
/// character before U+10FFFF, which Rho's ids, all ASCII, always do.
pub(super) const ID_PREFIX_MATCH: &str =
    "id >= ?1 and id < ?1 || char(1114111) and substr(id, 1, length(?1)) = ?1";

/// Resolves a session by id prefix across every workspace, returning each
/// match's file path and the workspace it belongs to, so a session can be
/// recovered by id from any directory and resumed under its own workspace.
///
/// A session file can accrue multiple index rows when it is recorded under more
/// than one `(workspace_key, id)`. Collapse those to one row per `path` (newest
/// `updated_at`, then stable `cwd`) so an unambiguous id still resolves once.
pub(super) fn matching_sessions_any_workspace(
    session_root: &Path,
    id_prefix: &str,
) -> anyhow::Result<Vec<(PathBuf, PathBuf)>> {
    let index = open_spelled(session_root)?;
    let connection = index.db.lock().expect("session index connection poisoned");
    // One row per path: `distinct path, cwd` still returns multiple rows when
    // the same file was indexed under different workspaces with different cwds.
    let mut statement = connection.prepare(&format!(
        "select path, cwd
         from (
             select path,
                    cwd,
                    row_number() over (
                        partition by path
                        order by updated_at desc, cwd asc
                    ) as rn
             from sessions
             where {ID_PREFIX_MATCH}
         )
         where rn = 1
         order by path asc"
    ))?;
    let rows = statement.query_map(params![id_prefix], |row| {
        let path: String = row.get(0)?;
        let cwd: String = row.get(1)?;
        Ok((index.spelling.to_own(path), PathBuf::from(cwd)))
    })?;
    let matches = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    let matches = still_saved(connection, matches, |(path, _)| path);
    Ok(prefer_exact(matches, id_prefix, path_id))
}

/// Those of `found` whose file, at `path`, is still there. Takes the
/// connection they were read on to release it first: a check can wait for the
/// disk, and every other list, lookup or save would wait with it.
fn still_saved<T>(
    connection: MutexGuard<'_, Connection>,
    mut found: Vec<T>,
    path: impl Fn(&T) -> &Path,
) -> Vec<T> {
    drop(connection);
    #[cfg(test)]
    before_file_check();
    found.retain(|item| path(item).exists());
    found
}

#[cfg(test)]
fn before_file_check() {
    BEFORE_FILE_CHECK.with(|hook| {
        if let Some(hook) = &*hook.borrow() {
            hook();
        }
    });
}

#[cfg(test)]
thread_local! {
    static BEFORE_FILE_CHECK: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
}

pub(super) fn sync_session_file(
    session_root: &Path,
    cwd: &Path,
    path: &Path,
) -> anyhow::Result<()> {
    sync_session_file_with_hook(session_root, cwd, path, || ())
}

fn sync_session_file_with_hook(
    session_root: &Path,
    cwd: &Path,
    path: &Path,
    before_transaction: impl FnOnce(),
) -> anyhow::Result<()> {
    let index = open_spelled(session_root)?;
    let stored_path = index.spelling.to_stored(path);
    let id = session_id_from_path(path)
        .ok_or_else(|| anyhow::anyhow!("session file has invalid name: {}", path.display()))?;
    let workspace_key = workspace_key(cwd);

    // Check staleness under the lock, then release it before the expensive
    // transcript parse so other index operations are not blocked during I/O.
    let (file_size, file_mtime) = session_file_stats(path);
    let followed = FollowingRows::now().contains(index.spelling.stored_root(), &workspace_key, &id);
    let needs_sync = {
        let connection = index.db.lock().expect("session index connection poisoned");
        !indexed_file(&connection, &workspace_key, &id)?.is_some_and(|indexed| {
            indexed.cwd == cwd.to_string_lossy()
                && (indexed.is_current(&stored_path, file_size, file_mtime)
                    || followed && indexed.stands_while_followed(&stored_path))
        })
    };

    if needs_sync {
        let record = summarize_session_file(path, cwd)?;
        anyhow::ensure!(
            record.summary.cwd == cwd,
            "session {} records workspace {}, but is stored under {}",
            record.summary.id,
            record.summary.cwd.display(),
            cwd.display()
        );
        before_transaction();
        let mut connection = index.db.lock().expect("session index connection poisoned");
        // A save may have written a newer row since the parse, and while its
        // session is open that row is not checked against the file again. So
        // look at both once no other writer can come between. Without a row,
        // write even an older record: `set_title` needs one to update. But not
        // once the file is gone: a deleted session's text must not come back.
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (file_size, file_mtime) = session_file_stats(path);
        let write = match indexed_file(&transaction, &workspace_key, &id)? {
            None => file_size.is_some(),
            Some(indexed) => {
                let unchanged = record.file_size == file_size && record.file_mtime == file_mtime;
                let already_synced = indexed.cwd == cwd.to_string_lossy()
                    && indexed.is_current(&stored_path, file_size, file_mtime);
                unchanged && !already_synced
            }
        };
        if write {
            upsert_record(&transaction, &stored_path, &workspace_key, &record)?;
        }
        transaction.commit()?;
    }
    Ok(())
}

/// Records a session whose header was just written, running as `agent` on
/// `engine`.
pub(super) fn record_created(
    session: &Session,
    created_at: u64,
    agent: Option<&str>,
    engine: Option<&SessionEngine>,
    provenance: SessionProvenance,
) -> anyhow::Result<()> {
    let (file_size, file_mtime) = session_file_stats(&session.path);
    let record = SessionIndexRecord {
        summary: SessionSummary {
            id: session.id.clone(),
            path: session.path.clone(),
            cwd: session.cwd.clone(),
            created_at,
            updated_at: created_at,
            message_count: 0,
            title: None,
            first_user_message: None,
            last_user_message: None,
            added_dirs: Vec::new(),
            origin: Some(provenance.origin),
            agent: agent.map(str::to_owned),
            started_by: provenance.started_by,
            runs_on: engine.and_then(SessionEngine::runtime),
            mark: None,
            place: None,
        },
        file_size,
        file_mtime,
        node_count: 0,
        branch_count: 0,
        active_leaf_id: None,
        effective_format_version: super::persistence::SESSION_VERSION,
        parent_session: provenance.parent,
    };
    record_snapshot_record(session, &record)
}

pub(super) fn set_title(
    session_root: &Path,
    cwd: &Path,
    id_prefix: &str,
    title: &str,
) -> anyhow::Result<()> {
    let paths = matching_session_paths(session_root, cwd, id_prefix)?;
    match paths.as_slice() {
        [] => anyhow::bail!("no session found matching '{id_prefix}'"),
        [path] => {
            let id = session_id_from_path(path).ok_or_else(|| {
                anyhow::anyhow!("session file has invalid name: {}", path.display())
            })?;
            update_title(
                session_root,
                "update sessions set title = ?3 where workspace_key = ?1 and id = ?2",
                params![workspace_key(cwd), id, title.trim()],
            )?;
            Ok(())
        }
        _ => anyhow::bail!("multiple sessions match '{id_prefix}'; use a longer UUID prefix"),
    }
}

/// Returns the stored title for an exact session id in a workspace, if any.
pub(super) fn title(session_root: &Path, cwd: &Path, id: &str) -> anyhow::Result<Option<String>> {
    // Opened, it would be made, also under `--no-save`.
    if !database_path(session_root).exists() {
        return Ok(None);
    }
    let index = open_spelled(session_root)?;
    let connection = index
        .reader
        .lock()
        .expect("session index connection poisoned");
    let title = connection
        .query_row(
            "select title from sessions where workspace_key = ?1 and id = ?2",
            params![workspace_key(cwd), id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?;
    Ok(title.flatten().filter(|value| !value.is_empty()))
}

/// Sets the title only when the index row still has no title.
///
/// Used by auto-title so a concurrent manual rename (`/title` or
/// `rho sessions rename`) always wins. Returns whether the row was updated.
pub(super) fn set_title_if_absent(
    session_root: &Path,
    cwd: &Path,
    id: &str,
    title: &str,
) -> anyhow::Result<bool> {
    let updated = update_title(
        session_root,
        "update sessions
         set title = ?3
         where workspace_key = ?1
           and id = ?2
           and (title is null or title = '')",
        params![workspace_key(cwd), id, title.trim()],
    )?;
    Ok(updated > 0)
}

/// Runs one title write and makes it durable. Titles cannot be rebuilt from
/// transcripts, so every title writer goes through here. Returns rows updated.
fn update_title(
    session_root: &Path,
    sql: &str,
    params: impl rusqlite::Params,
) -> anyhow::Result<usize> {
    let connection = open_index(session_root)?;
    let connection = connection
        .lock()
        .expect("session index connection poisoned");
    let updated = connection.execute(sql, params)?;
    if updated > 0 {
        // The title is already visible; say so rather than imply it was lost.
        sync_committed_writes(connection)
            .map_err(|error| error.context("title saved but could not be flushed to disk"))?;
    }
    Ok(updated)
}

/// Whether a save here could not write its row since this was last cleared: a
/// reconcile is due.
pub(super) static ROW_MISSED: AtomicBool = AtomicBool::new(false);

pub(super) fn record_snapshot_record(
    session: &Session,
    record: &SessionIndexRecord,
) -> anyhow::Result<()> {
    let save = || {
        let index = open_spelled(&session.session_root)?;
        let row = SavedRow {
            stored_path: index.spelling.to_stored(&session.path).into_owned(),
            workspace_key: session.workspace_key.clone(),
            record: record.clone(),
        };
        index.saves.save(&index.db, row)
    };
    save().inspect_err(|error| {
        ROW_MISSED.store(true, Ordering::Relaxed);
        tracing::warn!(target: "rho_coding_agent::session::index", session = %session.id, "could not write a session's row: {error:#}");
    })
}

#[derive(Debug, PartialEq, Eq)]
struct IndexedFile {
    cwd: String,
    /// As the row spells it (see [`RootSpelling`]).
    path: String,
    file_size: Option<i64>,
    file_mtime: Option<i64>,
    /// The transcript stamp `added_dirs` was read at, if it was.
    added_dirs_read_at: Option<FileStamp>,
    /// The transcript stamp `agent_starter` was read at, if it was.
    agent_starter_read_at: Option<FileStamp>,
    runs_on: Option<rho_protocol::AgentRuntime>,
    message_count: i64,
    /// Whether the row's last user message may be a checklist restatement, as
    /// an older Rho took one for a message.
    may_end_in_restatement: bool,
}

impl IndexedFile {
    /// Whether the row can be listed as it is, however far its transcript
    /// has gone on, while its session's saves here write it
    /// ([`FollowingRows`]). A save of settings alone counts no messages and
    /// may still be rewritten without one, so such a row is read as any is.
    fn stands_while_followed(&self, stored_path: &Path) -> bool {
        self.message_count > 0
            && self.file_size.is_some()
            && self.is_current(stored_path, self.file_size, self.file_mtime)
    }

    fn is_current(
        &self,
        stored_path: &Path,
        file_size: Option<i64>,
        file_mtime: Option<i64>,
    ) -> bool {
        self.path == stored_path.to_string_lossy().as_ref()
            && self.file_size == file_size
            && self.file_mtime == file_mtime
            && self.added_dirs_read_at == Some(FileStamp(file_size, file_mtime))
            && self.agent_starter_read_at == Some(FileStamp(file_size, file_mtime))
            && !self.may_end_in_restatement
    }
}

/// A transcript's `(file_size, file_mtime)`, as the index records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct FileStamp(Option<i64>, Option<i64>);

/// The `added_dirs` column: a session's saved roots and the transcript stamp
/// they were read at. Older Rho writes rows without touching this column, so
/// a row is current only while these roots were read at the row's own stamp;
/// otherwise the next sync re-summarizes it.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct StampedDirs {
    read_at: FileStamp,
    dirs: Vec<PathBuf>,
}

impl StampedDirs {
    fn of(record: &SessionIndexRecord) -> Self {
        Self {
            read_at: FileStamp(record.file_size, record.file_mtime),
            dirs: record.summary.added_dirs.clone(),
        }
    }

    fn encode(&self) -> String {
        // `AddedDirs` only admits UTF-8 paths, so encoding cannot fail.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The column's value; `None` when unset or unreadable, which only
    /// forces a re-summary.
    fn decode(column: Option<String>) -> Option<Self> {
        serde_json::from_str(&column?).ok()
    }
}

/// The `agent_starter` column: the agent a session runs as and the session
/// that started it through session control, as its header records them, and
/// the transcript stamp they were read at. Like [`StampedDirs`], it came
/// without a schema version: older Rho writes rows without touching this
/// column, leaving it unset on a row it inserts and at an older stamp on one
/// it updates, so a row is current only while these were read at the row's
/// own stamp; otherwise the next sync re-summarizes it. A header fact added
/// later needs a column of its own: a new key here would read as current
/// on every row this build stamped. The one key added since,
/// `handed_off_to`, comes with `reads_handoff`, without which a row is
/// stale, so a row an older build stamped is summarized again. It holds the
/// runtime a header names too, with `reads_runtime`, which only a file whose
/// format can name one needs, so no other row is summarized again.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct StampedAgentStarter {
    read_at: FileStamp,
    agent: Option<String>,
    started_by: Option<String>,
    /// [`SessionSummary::runs_on`], a transcript fact read with these at the
    /// same stamp, under the name an older build reads it by.
    #[serde(
        default,
        rename = "handed_off_to",
        skip_serializing_if = "Option::is_none"
    )]
    runs_on: Option<rho_protocol::AgentRuntime>,
    /// Whether the build that stamped the row read the runtime a handoff
    /// moved the session to: an older one leaves both out, at a stamp that
    /// may be the file's own.
    #[serde(default)]
    reads_handoff: bool,
    /// Whether it read the runtime the header names, likewise.
    #[serde(default)]
    reads_runtime: bool,
    /// Whether it knew a checklist restatement from a person's message, so
    /// that a last user message that reads as one is a person's.
    #[serde(default)]
    knows_restatements: bool,
}

impl StampedAgentStarter {
    fn of(record: &SessionIndexRecord) -> Self {
        Self {
            read_at: FileStamp(record.file_size, record.file_mtime),
            agent: record.summary.agent.clone(),
            started_by: record.summary.started_by.clone(),
            runs_on: record.summary.runs_on,
            reads_handoff: true,
            reads_runtime: true,
            knows_restatements: true,
        }
    }

    /// The stamp the facts of the row of a file of `format_version` are
    /// current at: none for a row a build that did not read them all stamped.
    fn current_at(self, format_version: u32) -> Option<FileStamp> {
        let names_runtime = format_version >= super::persistence::ENGINE_CHANGE_VERSION;
        (self.reads_handoff && (self.reads_runtime || !names_runtime)).then_some(self.read_at)
    }

    fn encode(&self) -> String {
        // Strings and integers only, so encoding cannot fail.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The column's value; `None` when unset or unreadable, which only
    /// forces a re-summary.
    fn decode(column: Option<String>) -> Option<Self> {
        serde_json::from_str(&column?).ok()
    }
}

fn indexed_file_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(IndexKey, IndexedFile)> {
    let stamped = StampedAgentStarter::decode(row.get(7)?);
    let reads_as_restatement = row
        .get_ref(10)?
        .as_str_or_null()?
        .is_some_and(crate::tools::todo::reads_as_restatement);
    let knows_restatements = stamped
        .as_ref()
        .is_some_and(|stamped| stamped.knows_restatements);
    let format_version = row.get(8)?;
    Ok((
        (row.get(0)?, row.get(1)?),
        IndexedFile {
            cwd: row.get(2)?,
            path: row.get(3)?,
            file_size: row.get(4)?,
            file_mtime: row.get(5)?,
            added_dirs_read_at: StampedDirs::decode(row.get(6)?).map(|dirs| dirs.read_at),
            runs_on: stamped.as_ref().and_then(|facts| facts.runs_on),
            agent_starter_read_at: stamped.and_then(|stamped| stamped.current_at(format_version)),
            message_count: row.get(9)?,
            may_end_in_restatement: reads_as_restatement && !knows_restatements,
        },
    ))
}

/// The header suffices if the active branch has no handoff or just
/// switched models on Rho. A missing or stale row cannot prove that.
pub(super) fn header_names_engine(
    root: &Path,
    cwd: &Path,
    id: &str,
    path: &Path,
    engine: Option<&SessionEngine>,
) -> anyhow::Result<bool> {
    let index = open_spelled(root)?;
    let key = workspace_key(cwd);
    let row = {
        let db = index
            .reader
            .lock()
            .expect("session index connection poisoned");
        indexed_file(&db, &key, id)?
    };
    let (size, mtime) = session_file_stats(path);
    Ok(row.is_some_and(|row| {
        size.is_some()
            && mtime.is_some()
            && (row.runs_on.is_none()
                || (row.runs_on == Some(rho_protocol::AgentRuntime::Rho) && engine.is_none()))
            && row.is_current(&index.spelling.to_stored(path), size, mtime)
    }))
}

/// The index row `workspace_key` and `id` name, if there is one.
fn indexed_file(
    connection: &Connection,
    workspace_key: &str,
    id: &str,
) -> rusqlite::Result<Option<IndexedFile>> {
    connection
        .prepare_cached(
            "select workspace_key, id, cwd, path, file_size, file_mtime,
                    added_dirs, agent_starter, effective_format_version, message_count,
                    last_user_message
             from sessions where workspace_key = ?1 and id = ?2",
        )?
        .query_row(params![workspace_key, id], indexed_file_from_row)
        .optional()
        .map(|row| row.map(|(_, indexed)| indexed))
}

/// Writes `record`'s row, whose transcript the index names `stored_path`.
fn upsert_record(
    connection: &Connection,
    stored_path: &Path,
    workspace_key: &str,
    record: &SessionIndexRecord,
) -> anyhow::Result<()> {
    let cwd = record.summary.cwd.to_string_lossy().to_string();
    let path = stored_path.to_string_lossy();
    let parent_workspace_key = record
        .parent_session
        .as_ref()
        .map(|parent| super::persistence::workspace_key(&parent.cwd));
    connection.execute(
        "insert into sessions (
            workspace_key,
            cwd,
            id,
            path,
            created_at,
            updated_at,
            message_count,
            title,
            first_user_message,
            last_user_message,
            added_dirs,
            file_size,
            file_mtime,
            node_count,
            branch_count,
            active_leaf_id,
            effective_format_version,
            origin,
            parent_workspace_key,
            parent_id,
            agent_starter
         ) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                   ?19, ?20, ?21)
         on conflict(workspace_key, id) do update set
            cwd = excluded.cwd,
            path = excluded.path,
            created_at = excluded.created_at,
            updated_at = excluded.updated_at,
            message_count = excluded.message_count,
            title = coalesce(sessions.title, excluded.title),
            first_user_message = excluded.first_user_message,
            last_user_message = excluded.last_user_message,
            added_dirs = excluded.added_dirs,
            file_size = excluded.file_size,
            file_mtime = excluded.file_mtime,
            node_count = excluded.node_count,
            branch_count = excluded.branch_count,
            active_leaf_id = excluded.active_leaf_id,
            effective_format_version = excluded.effective_format_version,
            origin = excluded.origin,
            parent_workspace_key = excluded.parent_workspace_key,
            parent_id = excluded.parent_id,
            agent_starter = excluded.agent_starter",
        params![
            workspace_key,
            cwd,
            record.summary.id.as_str(),
            path,
            clamp_u64_to_i64(record.summary.created_at),
            clamp_u64_to_i64(record.summary.updated_at),
            clamp_u64_to_i64(record.summary.message_count),
            record.summary.title.as_deref(),
            record.summary.first_user_message.as_deref(),
            record.summary.last_user_message.as_deref(),
            StampedDirs::of(record).encode(),
            record.file_size,
            record.file_mtime,
            clamp_u64_to_i64(record.node_count),
            clamp_u64_to_i64(record.branch_count),
            record.active_leaf_id.as_deref(),
            record.effective_format_version,
            record.summary.origin.map(encode_origin),
            parent_workspace_key,
            record
                .parent_session
                .as_ref()
                .map(|parent| parent.id.as_str()),
            StampedAgentStarter::of(record).encode(),
        ],
    )?;
    Ok(())
}

/// Drops index rows for sessions whose on-disk units are gone, in one commit.
pub(super) fn remove_sessions(session_root: &Path, sessions: &[IndexKey]) -> anyhow::Result<()> {
    if sessions.is_empty() {
        return Ok(());
    }
    let connection = open_index(session_root)?;
    let mut connection = connection
        .lock()
        .expect("session index connection poisoned");
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    {
        let mut statement =
            transaction.prepare("delete from sessions where workspace_key = ?1 and id = ?2")?;
        for (workspace_key, id) in sessions {
            statement.execute(params![workspace_key, id])?;
        }
    }
    transaction.commit()?;
    Ok(())
}

/// The columns [`summary_from_row`] reads, in its order.
const SUMMARY_COLUMNS: &str = "id, path, cwd, created_at, updated_at, message_count, title,
    first_user_message, last_user_message, added_dirs, origin, agent_starter, mark, place";

fn summary_from_row(
    spelling: &RootSpelling,
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<SessionSummary> {
    let (agent, started_by, runs_on) = StampedAgentStarter::decode(row.get(11)?)
        .map(|stamped| (stamped.agent, stamped.started_by, stamped.runs_on))
        .unwrap_or_default();
    let Arranged { mark, place } = Arranged::decode(row.get(12)?, row.get(13)?);
    Ok(SessionSummary {
        id: row.get(0)?,
        path: spelling.to_own(row.get(1)?),
        cwd: PathBuf::from(row.get::<_, String>(2)?),
        created_at: row.get::<_, i64>(3)?.max(0) as u64,
        updated_at: row.get::<_, i64>(4)?.max(0) as u64,
        message_count: row.get::<_, i64>(5)?.max(0) as u64,
        title: row.get(6)?,
        first_user_message: row.get(7)?,
        last_user_message: row.get(8)?,
        added_dirs: StampedDirs::decode(row.get(9)?)
            .map(|stamped| stamped.dirs)
            .unwrap_or_default(),
        origin: row.get::<_, Option<String>>(10)?.and_then(decode_origin),
        agent,
        started_by,
        runs_on,
        mark,
        place,
    })
}

/// The `origin` column holds the header's origin as the header encodes it.
fn encode_origin(origin: SessionOrigin) -> String {
    // A fieldless enum always serializes.
    serde_json::to_string(&origin).unwrap_or_default()
}

/// Reads the `origin` column; an origin this Rho does not know decodes as
/// [`SessionOrigin::Unknown`], like it does on the header.
fn decode_origin(column: String) -> Option<SessionOrigin> {
    serde_json::from_str(&column).ok()
}

#[cfg(test)]
#[path = "index_open_session_tests.rs"]
mod open_session_tests;

#[cfg(test)]
#[path = "index_sync_tests.rs"]
mod sync_tests;

#[cfg(test)]
#[path = "index_tests.rs"]
mod tests;
