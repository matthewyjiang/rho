//! Cross-project session listing against the global session index.
//!
//! Reconciliation mechanics live in the index module; this module owns the
//! canonical global summary queries.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rusqlite::{params, Connection, OptionalExtension};

use super::super::id_match::prefer_exact;
use super::{
    connection::OpenIndex,
    open_spelled,
    reconcile::reconcile_all_with_progress,
    reconcile_all_workspaces, still_saved, summary_from_row,
    walk::{Late, Progress, Waited, Walk, ANSWER_WITHIN},
    walked, workspace_key, RootSpelling, SessionSummary, SessionTarget, StampedAgentStarter,
    StampedDirs, ID_PREFIX_MATCH, SUMMARY_COLUMNS,
};

/// Where a saved session works, and which session it works for.
pub(in crate::session) struct Workplace {
    pub cwd: PathBuf,
    /// Its additional workspace directories, some possibly gone.
    pub added_dirs: Vec<PathBuf>,
    /// The id of the session that started it, or that owns it, as a
    /// subagent's parent does.
    pub starter: Option<String>,
}

/// The workplace of session `id`, from its index row alone; `None` for one
/// the index doesn't have.
pub(in crate::session) fn workplace(
    session_root: &Path,
    id: &str,
) -> anyhow::Result<Option<Workplace>> {
    let index = open_spelled(session_root)?;
    let connection = index.db.lock().expect("session index connection poisoned");
    let workplace = connection
        .query_row(
            "select cwd, added_dirs, agent_starter, parent_id from sessions
             where id = ?1 order by updated_at desc limit 1",
            [id],
            |row| {
                let started_by =
                    StampedAgentStarter::decode(row.get(2)?).and_then(|stamped| stamped.started_by);
                Ok(Workplace {
                    cwd: PathBuf::from(row.get::<_, String>(0)?),
                    added_dirs: StampedDirs::decode(row.get(1)?)
                        .map(|stamped| stamped.dirs)
                        .unwrap_or_default(),
                    starter: started_by.or(row.get(3)?),
                })
            },
        )
        .optional()?;
    Ok(workplace)
}

/// The sessions of the rows `filter`, a `where` clause or nothing, selects.
///
/// In no order, for the caller to sort once it released `connection`: a row
/// carries whole messages, and a sort of those in SQL outgrows the
/// connection's page cache and goes through temporary files.
pub(super) fn read_unsorted(
    connection: &Connection,
    spelling: &RootSpelling,
    filter: &str,
    params: impl rusqlite::Params,
) -> rusqlite::Result<Vec<SessionSummary>> {
    let mut statement =
        connection.prepare(&format!("select {SUMMARY_COLUMNS} from sessions {filter}"))?;
    let summaries = statement
        .query_map(params, |row| summary_from_row(spelling, row))?
        .collect();
    #[cfg(test)]
    SQL_SORTS.with(|sorts| {
        let sorted = statement.get_status(rusqlite::StatementStatus::Sort);
        sorts.borrow_mut().push(sorted);
    });
    summaries
}

#[cfg(test)]
thread_local! {
    /// How often each [`read_unsorted`] of this thread sorted in SQL.
    pub(super) static SQL_SORTS: std::cell::RefCell<Vec<i32>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// One row of each file, the newest and then the one of the first `cwd`, in
/// [`sort_newest_first`]'s order. Compares text, as SQL would: [`Path`]
/// orders `/a/b` before `/a-b`.
pub(super) fn one_row_per_file(mut summaries: Vec<SessionSummary>) -> Vec<SessionSummary> {
    summaries.sort_by(|left, right| {
        left.path
            .as_os_str()
            .cmp(right.path.as_os_str())
            .then_with(|| right.updated_at.cmp(&left.updated_at))
            .then_with(|| left.cwd.as_os_str().cmp(right.cwd.as_os_str()))
    });
    summaries.dedup_by(|later, kept| later.path.as_os_str() == kept.path.as_os_str());
    sort_newest_first(&mut summaries);
    summaries
}

/// Newest first, then by id, then by workspace, as the catalog pages them.
pub(super) fn sort_newest_first(summaries: &mut [SessionSummary]) {
    summaries.sort_by(|left, right| {
        (right.updated_at, right.created_at)
            .cmp(&(left.updated_at, left.created_at))
            .then_with(|| left.id.cmp(&right.id))
            .then_with(|| left.cwd.as_os_str().cmp(right.cwd.as_os_str()))
    });
}

/// Lists sessions across every workspace under `session_root`.
///
/// Reconciles the global index against on-disk units in one pass, then reads
/// summaries from SQLite. This avoids the per-workspace sync loop that made
/// cross-project listing scale with workspace count instead of change count.
pub(in crate::session) fn list_all_sessions(
    session_root: &Path,
) -> anyhow::Result<Vec<SessionSummary>> {
    reconcile_all_workspaces(session_root)?;
    let index = open_spelled(session_root)?;
    let connection = index
        .reader
        .lock()
        .expect("session index connection poisoned");
    let summaries = read_unsorted(&connection, &index.spelling, "", [])?;
    let summaries = still_saved(connection, summaries, |summary| &summary.path);
    Ok(one_row_per_file(summaries))
}

/// [`list_all_sessions`], but not waiting for a disk that is slow to say what
/// is saved: then it lists what the index has, and calls `late` if that turns
/// out to lack a session or to have one that is gone.
pub(in crate::session) fn list_all_sessions_soon(
    session_root: &Path,
    late: &Late,
) -> anyhow::Result<Vec<SessionSummary>> {
    let index = open_spelled(session_root)?;
    if !index.walks.has_compared() {
        let connection = index
            .reader
            .lock()
            .expect("session index connection poisoned");
        let is_recorded = walked::is_recorded(&connection, index.spelling.stored_root())?;
        drop(connection);
        if is_recorded {
            index.walks.compared_all();
        }
    }
    let (root, walked_index) = (session_root.to_owned(), index.clone());
    let walk: Walk = Arc::new(move |progress: &Progress| {
        reconcile_all_with_progress(&root, progress)?;
        if let Err(error) = record_walked(&walked_index) {
            tracing::warn!(%error, "could not note in the session index that it was compared with every file");
        }
        Ok(())
    });
    let waited = index.walks.wait(&walk, ANSWER_WITHIN, late)?;
    let connection = index
        .reader
        .lock()
        .expect("session index connection poisoned");
    let summaries = read_unsorted(&connection, &index.spelling, "", [])?;
    let summaries = match waited {
        Waited::Whole => still_saved(connection, summaries, |summary| &summary.path),
        // Asking after each file would wait for the same disk.
        Waited::InTime => summaries,
    };
    Ok(one_row_per_file(summaries))
}

/// Notes in `index` that a walk has ended for it, unless that is noted or the
/// walk found no session root to compare it with.
fn record_walked(index: &OpenIndex) -> rusqlite::Result<()> {
    let root = index.spelling.stored_root();
    let is_recorded = {
        let connection = index
            .reader
            .lock()
            .expect("session index connection poisoned");
        walked::is_recorded(&connection, root)?
    };
    if is_recorded || !index.walks.has_compared() {
        return Ok(());
    }
    let connection = index.db.lock().expect("session index connection poisoned");
    walked::record(&connection, root)
}

/// The saved sessions `parent` owns, oldest first: those whose header names
/// it as their parent, in any workspace, the rows a delete of it follows;
/// those whose file is gone are skipped. Reads the index only: a caller
/// syncs `parent`'s workspace first, so a child saved there that the index
/// has not seen yet is found; a child saved in another workspace is found
/// by the row its creation recorded.
pub(in crate::session) fn child_summaries(
    session_root: &Path,
    parent: &SessionTarget,
) -> anyhow::Result<Vec<SessionSummary>> {
    let index = open_spelled(session_root)?;
    let connection = index.db.lock().expect("session index connection poisoned");
    let mut statement = connection.prepare(&format!(
        "select {SUMMARY_COLUMNS}
         from (
             select {SUMMARY_COLUMNS},
                    row_number() over (
                        partition by path
                        order by updated_at desc, cwd asc
                    ) as rn
             from sessions
             where parent_workspace_key = ?1 and parent_id = ?2
         )
         where rn = 1
         order by created_at asc, id asc"
    ))?;
    let rows = statement.query_map(params![workspace_key(&parent.cwd), parent.id], |row| {
        summary_from_row(&index.spelling, row)
    })?;
    let summaries = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    Ok(still_saved(connection, summaries, |summary| &summary.path))
}

/// Returns index summaries whose id starts with `id_prefix` (any workspace).
///
/// Does not scan the filesystem. Callers that need brand-new unindexed units
/// should use [`list_all_sessions`] or a workspace list.
pub(in crate::session) fn summaries_matching_id_prefix(
    session_root: &Path,
    id_prefix: &str,
) -> anyhow::Result<Vec<SessionSummary>> {
    let index = open_spelled(session_root)?;
    let connection = index.db.lock().expect("session index connection poisoned");
    let mut statement = connection.prepare(&format!(
        "select {SUMMARY_COLUMNS}
         from (
             select {SUMMARY_COLUMNS},
                    row_number() over (
                        partition by path
                        order by updated_at desc, cwd asc
                    ) as rn
             from sessions
             where {ID_PREFIX_MATCH}
         )
         where rn = 1
         order by updated_at desc, created_at desc, id asc"
    ))?;
    let rows = statement.query_map(params![id_prefix], |row| {
        summary_from_row(&index.spelling, row)
    })?;
    let summaries = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    let summaries = still_saved(connection, summaries, |summary| &summary.path);
    Ok(prefer_exact(summaries, id_prefix, |summary| {
        Some(summary.id.clone())
    }))
}
