//! Cross-project session listing against the global session index.
//!
//! Reconciliation mechanics live in the index module; this module owns the
//! canonical global summary queries.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use rusqlite::{params, Connection, OptionalExtension};

use super::super::id_match::prefer_exact;
use super::{
    indexed_file, open_spelled,
    reconcile::{reconcile_to_list, ReconcileScope, RowsBehind, WhenBusy},
    still_saved, summary_from_row, workspace_key, RootSpelling, SessionSummary, SessionTarget,
    StampedAgentStarter, StampedDirs, ID_PREFIX_MATCH, SUMMARY_COLUMNS,
    SUMMARY_COLUMNS_BUT_MESSAGES,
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

/// Which messages a list reads. Rows hold them whole, so they are most of the
/// index.
#[derive(Clone, Copy)]
pub(in crate::session) enum Messages {
    Whole,
    /// None but those of transcripts it had to read, for a caller that needs
    /// none, or shows a few of the sessions and has [`read_messages`] read
    /// theirs.
    LeftOut,
}

/// Whose transcripts a list of every workspace checks to be still there, once
/// it read the rows.
#[derive(Clone, Copy)]
pub(in crate::session) enum FileCheck {
    Every,
    /// None, for a caller that checks those it shows.
    LeftToCaller,
}

/// The sessions of the rows `filter`, a `where` clause or nothing, selects.
///
/// In no order, for the caller to sort once it released `connection`: a row
/// may carry whole messages, and a sort of those in SQL outgrows the
/// connection's page cache and goes through temporary files.
pub(super) fn read_unsorted(
    connection: &Connection,
    spelling: &RootSpelling,
    messages: Messages,
    filter: &str,
    params: impl rusqlite::Params,
) -> rusqlite::Result<Vec<SessionSummary>> {
    let columns = match messages {
        Messages::Whole => SUMMARY_COLUMNS,
        Messages::LeftOut => SUMMARY_COLUMNS_BUT_MESSAGES,
    };
    let mut statement = connection.prepare(&format!("select {columns} from sessions {filter}"))?;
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

/// As [`read_unsorted`], with the rows of `behind` as they would read once
/// written. `filter` must select the rows `behind` was looked for in.
///
/// A row that changed since it was scanned has been written by its session or
/// by an earlier list, so it is listed as it is.
pub(super) fn read_with_behind(
    connection: &Connection,
    spelling: &RootSpelling,
    messages: Messages,
    filter: &str,
    params: impl rusqlite::Params,
    behind: Option<&RowsBehind>,
) -> rusqlite::Result<Vec<SessionSummary>> {
    let Some(behind) = behind else {
        return read_unsorted(connection, spelling, messages, filter, params);
    };
    // One snapshot, so each row compared below is the one listed.
    let connection = &connection.unchecked_transaction()?;
    let mut summaries = read_unsorted(connection, spelling, messages, filter, params)?;
    // By what tells a listed row from the others: `None` for one to leave out.
    let mut listed_as = HashMap::new();
    let changed = behind
        .changed
        .iter()
        .map(|(key, record)| (key, Some(&record.summary)));
    let stale = behind.stale.iter().map(|key| (key, None));
    for (key, summary) in changed.chain(stale) {
        let row = indexed_file(connection, &key.0, &key.1)?;
        if row.as_ref() != behind.scanned.get(key) {
            continue;
        }
        let summary = summary.map(|summary| SessionSummary {
            path: spelling.to_own(summary.path.to_string_lossy().into_owned()),
            ..summary.clone()
        });
        match row {
            Some(row) => {
                let place = (key.1.clone(), spelling.to_own(row.path), row.cwd.into());
                listed_as.insert(place, summary);
            }
            None => summaries.extend(summary),
        }
    }
    summaries.retain_mut(|listed| {
        let place = (listed.id.clone(), listed.path.clone(), listed.cwd.clone());
        match listed_as.remove(&place) {
            None => true,
            Some(None) => false,
            Some(Some(read)) => {
                // Only the row holds a title a person gave and a mark.
                *listed = SessionSummary {
                    title: listed.title.take().or(read.title),
                    mark: listed.mark.take(),
                    ..read
                };
                true
            }
        }
    });
    Ok(summaries)
}

#[cfg(test)]
thread_local! {
    /// Runs once, before the next [`read_messages`] of this thread reads.
    pub(in crate::session) static BEFORE_MESSAGES: std::cell::Cell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::Cell::new(None) };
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

/// [`list_all_when`], for a list a person looks at.
#[cfg(test)]
pub(in crate::session) fn list_all_sessions(
    session_root: &Path,
) -> anyhow::Result<Vec<SessionSummary>> {
    list_all_when(
        session_root,
        WhenBusy::Answer,
        Messages::Whole,
        FileCheck::Every,
    )
}

/// Lists sessions across every workspace under `session_root`.
///
/// Reconciles the global index against on-disk units in one pass, then reads
/// summaries from SQLite. This avoids the per-workspace sync loop that made
/// cross-project listing scale with workspace count instead of change count.
pub(in crate::session) fn list_all_when(
    session_root: &Path,
    when_busy: WhenBusy,
    messages: Messages,
    check: FileCheck,
) -> anyhow::Result<Vec<SessionSummary>> {
    let behind = reconcile_to_list(session_root, ReconcileScope::All, when_busy)?;
    let index = open_spelled(session_root)?;
    let connection = index
        .reader
        .lock()
        .expect("session index connection poisoned");
    let summaries = read_with_behind(
        &connection,
        &index.spelling,
        messages,
        "",
        [],
        behind.as_deref(),
    )?;
    let summaries = match check {
        FileCheck::Every => still_saved(connection, summaries, |summary| &summary.path),
        FileCheck::LeftToCaller => {
            drop(connection);
            #[cfg(test)]
            super::before_file_check();
            summaries
        }
    };
    Ok(one_row_per_file(summaries))
}

/// Reads the messages a list left out ([`Messages::LeftOut`]) of the sessions
/// in `shown`, each `summary` of one.
///
/// The list checked files since it read the rows, which no one should hold
/// the connection for, so a session may have saved or been deleted meanwhile.
/// One that saved is shown as it is now, in the place the list gave it. One
/// that is gone is left out.
pub(in crate::session) fn read_messages<T>(
    session_root: &Path,
    shown: &mut Vec<T>,
    summary: impl Fn(&mut T) -> &mut SessionSummary,
) -> anyhow::Result<()> {
    #[cfg(test)]
    BEFORE_MESSAGES.with(|hook| {
        if let Some(hook) = hook.take() {
            hook();
        }
    });
    // Where nothing is saved there may be no index, and `--no-save` lets none
    // be made.
    if shown.is_empty() {
        return Ok(());
    }
    let index = open_spelled(session_root)?;
    let connection = index
        .reader
        .lock()
        .expect("session index connection poisoned");
    // One transaction, so SQLite locks the file once and not for each row.
    let transaction = connection.unchecked_transaction()?;
    let mut statement = transaction.prepare(
        "select updated_at, message_count, title, first_user_message, last_user_message
         from sessions where workspace_key = ?1 and id = ?2",
    )?;
    let mut has_row = Vec::with_capacity(shown.len());
    for item in &mut *shown {
        let summary = summary(item);
        if summary.first_user_message.is_some() || summary.last_user_message.is_some() {
            has_row.push(true);
            continue;
        }
        let row = statement
            .query_row(params![workspace_key(&summary.cwd), summary.id], |row| {
                let updated_at = row.get::<_, i64>(0)?.max(0) as u64;
                let message_count = row.get::<_, i64>(1)?.max(0) as u64;
                // The transcript was read and is ahead of its row.
                if (updated_at, message_count) < (summary.updated_at, summary.message_count) {
                    return Ok(());
                }
                summary.updated_at = updated_at;
                summary.message_count = message_count;
                summary.title = row.get(2)?;
                summary.first_user_message = row.get(3)?;
                summary.last_user_message = row.get(4)?;
                Ok(())
            })
            .optional()?;
        has_row.push(row.is_some());
    }
    drop(statement);
    drop(transaction);
    drop(connection);
    let mut has_row = has_row.into_iter();
    shown.retain_mut(|item| has_row.next().unwrap_or(true) || summary(item).path.exists());
    Ok(())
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
