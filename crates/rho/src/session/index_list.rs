//! Cross-project session listing against the global session index.
//!
//! Reconciliation mechanics live in the index module; this module owns the
//! canonical global summary queries.

use std::path::{Path, PathBuf};

use rusqlite::{params, OptionalExtension};

use super::super::id_match::prefer_exact;
use super::{
    open_spelled, reconcile_all_workspaces, summary_from_row, workspace_key, SessionSummary,
    SessionTarget, StampedAgentStarter, StampedDirs, ID_PREFIX_MATCH, SUMMARY_COLUMNS,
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
         )
         where rn = 1
         order by updated_at desc, created_at desc, id asc"
    ))?;
    let rows = statement.query_map([], |row| summary_from_row(&index.spelling, row))?;
    Ok(rows
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|summary| summary.path.exists())
        .collect())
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
    Ok(rows
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|summary| summary.path.exists())
        .collect())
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
    let summaries = rows
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|summary| summary.path.exists())
        .collect();
    Ok(prefer_exact(summaries, id_prefix, |summary| {
        Some(summary.id.clone())
    }))
}
