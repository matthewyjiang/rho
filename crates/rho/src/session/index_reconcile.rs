//! Brings the index in line with the transcripts on disk.
//!
//! Every session list does this first, in every Rho process that shares the
//! index, and SQLite allows one writer at a time. So the scan, which reads
//! the header of each transcript whose size or time differs from its row's,
//! runs without the write lock, and the lock is taken only to write rows that
//! changed, checking again just those. A session whose saves in this process
//! write its row ([`FollowingRows`]) is not read when its file is ahead: that
//! save's own row write follows.
//!
//! A list doesn't wait for the writer ([`reconcile_for_list`]): while saves
//! or another process hold it, the list shows what this module read, and the
//! rows are written off its path.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, TryLockError},
    thread::JoinHandle,
    time::Duration,
};

use rusqlite::{params, Connection, Transaction, TransactionBehavior};

use super::super::{
    layout::is_dir_entry,
    lease::FollowingRows,
    persistence::{
        file_stats, read_session_cwd, session_dir_in_root, session_file_stats,
        summarize_session_file, workspace_key, SessionUnit,
    },
    SessionIndexRecord,
};
use super::{
    indexed_file, indexed_file_from_row, open_spelled, schema::ensure_listing_index, upsert_record,
    IndexedFile, OpenIndex,
};
use crate::sqlite_support::{is_lock_contention, BUSY_TIMEOUT};

pub(in crate::session) fn sync_workspace(session_root: &Path, cwd: &Path) -> anyhow::Result<()> {
    reconcile_sessions(
        session_root,
        ReconcileScope::Workspace {
            workspace_key: workspace_key(cwd),
        },
    )
}

pub(in crate::session) fn reconcile_all_workspaces(session_root: &Path) -> anyhow::Result<()> {
    reconcile_sessions(session_root, ReconcileScope::All)
}

/// What a list does about rows behind their transcripts while the index's
/// writer is busy.
#[derive(Clone, Copy, Debug)]
pub(in crate::session) enum WhenBusy {
    /// Waits and writes them, for a caller that goes on to use the rows.
    Wait,
    /// Shows what the transcripts hold and leaves the write for later, for a
    /// list a person looks at.
    Answer,
}

/// Brings the rows in `scope` in line as `when_busy` says. Returns those left
/// behind, for the list to show what they lack.
pub(super) fn reconcile_to_list(
    session_root: &Path,
    scope: ReconcileScope,
    when_busy: WhenBusy,
) -> anyhow::Result<Option<Arc<RowsBehind>>> {
    match when_busy {
        WhenBusy::Wait => reconcile_sessions(session_root, scope).map(|()| None),
        WhenBusy::Answer => reconcile_for_list(session_root, scope),
    }
}

/// `(workspace_key, id)`: one index row.
pub(in crate::session) type IndexKey = (String, String);

pub(super) enum ReconcileScope {
    Workspace { workspace_key: String },
    All,
}

struct ScannedSession {
    key: IndexKey,
    /// `None` when the session's row stands without its file, which was not
    /// opened then.
    to_read: Option<Transcript>,
}

struct Transcript {
    path: PathBuf,
    cwd: PathBuf,
}

/// Rows that are behind their transcripts, and what those hold.
pub(super) struct RowsBehind {
    index: OpenIndex,
    /// The rows as they were before the transcripts were read.
    pub(super) scanned: HashMap<IndexKey, IndexedFile>,
    pub(super) changed: Vec<(IndexKey, SessionIndexRecord)>,
    /// Rows no transcript of their workspace stands behind any more.
    pub(super) stale: HashSet<IndexKey>,
}

/// How long to wait for the write lock every Rho process shares.
#[derive(Clone, Copy)]
enum SharedLock {
    Wait,
    OnlyIfFree,
}

/// Brings the rows in `scope` in line, waiting for the writer.
fn reconcile_sessions(session_root: &Path, scope: ReconcileScope) -> anyhow::Result<()> {
    reconcile_sessions_with_hook(session_root, scope, || Ok(()))
}

pub(super) fn reconcile_sessions_with_hook<F>(
    session_root: &Path,
    scope: ReconcileScope,
    before_transaction: F,
) -> anyhow::Result<()>
where
    F: FnOnce() -> anyhow::Result<()>,
{
    let Some(behind) = rows_behind(session_root, &scope)? else {
        return Ok(());
    };
    before_transaction()?;
    let writer = behind
        .index
        .db
        .lock()
        .expect("session index connection poisoned");
    behind.write(&writer, SharedLock::Wait)?;
    Ok(())
}

/// Brings the rows in `scope` in line if the writer is free at once. If it
/// isn't, returns the rows behind, for the list to show what they lack, and
/// leaves their write to a thread of its own.
fn reconcile_for_list(
    session_root: &Path,
    scope: ReconcileScope,
) -> anyhow::Result<Option<Arc<RowsBehind>>> {
    let Some(behind) = rows_behind(session_root, &scope)? else {
        return Ok(None);
    };
    let written = match behind.index.db.try_lock() {
        Ok(writer) => behind.write(&writer, SharedLock::OnlyIfFree)?,
        Err(TryLockError::WouldBlock) => false,
        Err(TryLockError::Poisoned(_)) => panic!("session index connection poisoned"),
    };
    if written {
        return Ok(None);
    }
    let behind = Arc::new(behind);
    write_later(session_root, &behind);
    Ok(Some(behind))
}

/// The writes [`write_later`] started, by session root.
static WRITING_LATER: Mutex<BTreeMap<PathBuf, JoinHandle<()>>> = Mutex::new(BTreeMap::new());

/// Writes `behind` once this process's other writers let it, at most one such
/// write per session root at a time: what one leaves out, the next list finds
/// again. Another process may hold SQLite's lock for minutes, as a `VACUUM`
/// does, and every save here would wait behind this one, so it doesn't wait
/// for that.
fn write_later(session_root: &Path, behind: &Arc<RowsBehind>) {
    let mut writing = WRITING_LATER.lock().unwrap_or_else(PoisonError::into_inner);
    if writing
        .get(session_root)
        .is_some_and(|write| !write.is_finished())
    {
        return;
    }
    let behind = Arc::clone(behind);
    let write = move || {
        let writer = behind
            .index
            .db
            .lock()
            .expect("session index connection poisoned");
        if let Err(error) = behind.write(&writer, SharedLock::OnlyIfFree) {
            tracing::warn!("could not bring the session index in line: {error:#}");
        }
    };
    match std::thread::Builder::new()
        .name("session-index".into())
        .spawn(write)
    {
        Ok(write) => drop(writing.insert(session_root.to_owned(), write)),
        Err(error) => tracing::warn!("could not start a session index write: {error}"),
    }
}

/// Waits for the write [`write_later`] started for `session_root`, if any.
#[cfg(test)]
pub(super) fn finish_later_write(session_root: &Path) {
    let write = WRITING_LATER.lock().unwrap().remove(session_root);
    if let Some(write) = write {
        write.join().unwrap();
    }
}

/// The rows in `scope` that are behind the transcripts, `None` when none is.
fn rows_behind(session_root: &Path, scope: &ReconcileScope) -> anyhow::Result<Option<RowsBehind>> {
    let index = open_spelled(session_root)?;
    let opened_root = session_root;
    // Everything below compares with rows and writes them, so it reads the
    // transcripts under the name rows give the root.
    let session_root = index.spelling.stored_root();
    if !session_root.is_dir() {
        // The home moved since its index was opened. That is no evidence that
        // its sessions, whose titles and marks only the rows hold, are gone.
        return Ok(None);
    }
    let scanned_rows = {
        let connection = index
            .reader
            .lock()
            .expect("session index connection poisoned");
        indexed_files_for_scope(&connection, scope)?
    };

    let following = FollowingRows::now();
    let on_disk = scan_sessions(session_root, scope, &scanned_rows, |(workspace, id)| {
        following.contains(opened_root, workspace, id)
    })?;
    let seen = on_disk
        .iter()
        .map(|session| session.key.clone())
        .collect::<HashSet<_>>();
    let mut changed = Vec::new();
    for session in on_disk {
        let Some(transcript) = session.to_read else {
            continue;
        };
        if let Ok(record) = summarize_session_file(&transcript.path, &transcript.cwd) {
            if record.summary.cwd == transcript.cwd {
                changed.push((session.key, record));
            }
        }
    }
    let refreshed = changed.iter().map(|(key, _)| key).collect::<HashSet<_>>();
    let stale = scanned_rows
        .iter()
        .filter(|(key, indexed)| {
            !refreshed.contains(key)
                && (!seen.contains(*key)
                    || !indexed_record_belongs_to_workspace(session_root, key, indexed))
        })
        .map(|(key, _)| key.clone())
        .collect::<HashSet<_>>();

    // Most lists find nothing to write. They must not wait for, or make
    // others wait for, the one write lock every Rho process shares.
    if changed.is_empty() && stale.is_empty() {
        return Ok(None);
    }
    Ok(Some(RowsBehind {
        index,
        scanned: scanned_rows,
        changed,
        stale,
    }))
}

impl RowsBehind {
    /// Writes the rows on `writer`, the index's locked write connection.
    /// Returns false when another process holds the lock `lock` won't wait
    /// for.
    fn write(&self, writer: &Connection, lock: SharedLock) -> anyhow::Result<bool> {
        let session_root = self.index.spelling.stored_root();
        // IMMEDIATE excludes writers from other Rho processes too. Check again
        // under it, so a stale scan cannot undo a concurrent sync, but only the
        // sessions about to be written: whatever else changed since the scan is
        // the next reconciliation's.
        let begin = || Transaction::new_unchecked(writer, TransactionBehavior::Immediate);
        let transaction = match lock {
            SharedLock::Wait => begin()?,
            SharedLock::OnlyIfFree => {
                writer.busy_timeout(Duration::ZERO)?;
                let begun = begin();
                writer.busy_timeout(BUSY_TIMEOUT)?;
                match begun {
                    Ok(transaction) => transaction,
                    Err(error) if is_lock_contention(&error) => return Ok(false),
                    Err(error) => return Err(error.into()),
                }
            }
        };
        let mut upserts = Vec::with_capacity(self.changed.len());
        for changed in &self.changed {
            let (key, record) = changed;
            let path = &record.summary.path;
            let (file_size, file_mtime) = session_file_stats(path);
            let unchanged = record.file_size == file_size
                && record.file_mtime == file_mtime
                && transcript_matches_workspace(session_root, key, path, &record.summary.cwd);
            let already_synced =
                indexed_file(&transaction, &key.0, &key.1)?.is_some_and(|indexed| {
                    indexed.cwd == record.summary.cwd.to_string_lossy()
                        && indexed_record_belongs_to_workspace(session_root, key, &indexed)
                        && indexed.is_current(path, file_size, file_mtime)
                });
            if unchanged && !already_synced {
                upserts.push(changed);
            }
        }
        let on_disk = sessions_on_disk(session_root, &self.stale)?;
        let mut deletes = Vec::with_capacity(self.stale.len());
        for key in &self.stale {
            let scanned_row = &self.scanned[key];
            let still_stale = !on_disk.contains(key)
                || !indexed_record_belongs_to_workspace(session_root, key, scanned_row);
            if still_stale
                && indexed_file(&transaction, &key.0, &key.1)?.as_ref() == Some(scanned_row)
            {
                deletes.push(key);
            }
        }

        apply_reconciliation_transaction(transaction, upserts, deletes)?;
        ensure_listing_index(writer);
        Ok(true)
    }
}

fn scan_sessions(
    session_root: &Path,
    scope: &ReconcileScope,
    indexed_files: &HashMap<IndexKey, IndexedFile>,
    is_followed: impl Fn(&IndexKey) -> bool,
) -> anyhow::Result<Vec<ScannedSession>> {
    let mut scanned = Vec::new();
    let is_current = |key: &IndexKey, transcript: &Path, looked: Option<&fs::Metadata>| {
        indexed_files.get(key).is_some_and(|indexed| {
            let (file_size, file_mtime) = file_stats(looked);
            indexed_record_belongs_to_workspace(session_root, key, indexed)
                && (indexed.is_current(transcript, file_size, file_mtime)
                    || indexed.stands_while_followed(transcript) && is_followed(key))
        })
    };
    match scope {
        ReconcileScope::Workspace { workspace_key } => scan_workspace_dir(
            &session_root.join(workspace_key),
            workspace_key,
            |_| true,
            is_current,
            &mut scanned,
        )?,
        ReconcileScope::All => {
            if !session_root.is_dir() {
                return Ok(scanned);
            }
            for entry in fs::read_dir(session_root)? {
                let entry = entry?;
                if !is_dir_entry(&entry) {
                    continue;
                }
                let workspace_dir = entry.path();
                let Some(workspace_key) = workspace_dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned)
                else {
                    continue;
                };
                scan_workspace_dir(
                    &workspace_dir,
                    &workspace_key,
                    |_| true,
                    is_current,
                    &mut scanned,
                )?;
            }
        }
    }
    Ok(scanned)
}

/// Which of `keys` have a transcript on disk, reading only those sessions'
/// headers.
fn sessions_on_disk(
    session_root: &Path,
    keys: &HashSet<IndexKey>,
) -> anyhow::Result<HashSet<IndexKey>> {
    let mut ids_by_workspace = HashMap::<&str, HashSet<&str>>::new();
    for (workspace_key, id) in keys {
        ids_by_workspace
            .entry(workspace_key)
            .or_default()
            .insert(id);
    }
    let mut scanned = Vec::new();
    for (workspace_key, ids) in ids_by_workspace {
        let dir = session_root.join(workspace_key);
        scan_workspace_dir(
            &dir,
            workspace_key,
            |id| ids.contains(id),
            |_, _, _| false,
            &mut scanned,
        )?;
    }
    Ok(scanned.into_iter().map(|session| session.key).collect())
}

/// Adds the sessions saved in workspace directory `dir` whose id is `wanted`,
/// reading the header of each that no row `is_current` for.
fn scan_workspace_dir(
    dir: &Path,
    expected_workspace_key: &str,
    wanted: impl Fn(&str) -> bool,
    is_current: impl Fn(&IndexKey, &Path, Option<&fs::Metadata>) -> bool,
    scanned: &mut Vec<ScannedSession>,
) -> anyhow::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) if !dir.is_dir() => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let Some((unit, looked)) = SessionUnit::from_entry(&entry?) else {
            continue;
        };
        let Some(id) = unit.id() else {
            continue;
        };
        if !wanted(&id) {
            continue;
        }
        let transcript = unit.transcript_path();
        let key = (expected_workspace_key.to_owned(), id);
        if is_current(&key, &transcript, looked.as_ref()) {
            scanned.push(ScannedSession { key, to_read: None });
            continue;
        }
        let Ok(cwd) = read_session_cwd(&transcript) else {
            continue;
        };
        if workspace_key(&cwd) != expected_workspace_key {
            continue;
        }
        scanned.push(ScannedSession {
            key,
            to_read: Some(Transcript {
                path: transcript,
                cwd,
            }),
        });
    }
    Ok(())
}

fn indexed_files_for_scope(
    connection: &Connection,
    scope: &ReconcileScope,
) -> rusqlite::Result<HashMap<IndexKey, IndexedFile>> {
    match scope {
        ReconcileScope::Workspace { workspace_key } => {
            let mut statement = connection.prepare(
                "select workspace_key, id, cwd, path, file_size, file_mtime,
                        added_dirs, agent_starter, effective_format_version, message_count
                 from sessions where workspace_key = ?1",
            )?;
            let rows = statement.query_map(params![workspace_key], indexed_file_from_row)?;
            rows.collect()
        }
        ReconcileScope::All => {
            let mut statement = connection.prepare(
                "select workspace_key, id, cwd, path, file_size, file_mtime,
                        added_dirs, agent_starter, effective_format_version, message_count
                 from sessions",
            )?;
            let rows = statement.query_map([], indexed_file_from_row)?;
            rows.collect()
        }
    }
}

fn indexed_record_belongs_to_workspace(
    session_root: &Path,
    key: &IndexKey,
    indexed: &IndexedFile,
) -> bool {
    let expected_dir = session_root.join(&key.0);
    session_dir_in_root(session_root, Path::new(&indexed.cwd)) == expected_dir
        && Path::new(&indexed.path).starts_with(expected_dir)
}

fn transcript_matches_workspace(
    session_root: &Path,
    key: &IndexKey,
    path: &Path,
    expected_cwd: &Path,
) -> bool {
    let expected_dir = session_root.join(&key.0);
    session_dir_in_root(session_root, expected_cwd) == expected_dir
        && path.starts_with(expected_dir)
        && read_session_cwd(path).is_ok_and(|cwd| cwd == expected_cwd)
}

/// Applies upserts and stale deletes in one SQLite transaction.
#[cfg(test)]
pub(super) fn apply_reconciliation_updates(
    connection: &mut Connection,
    records: &[(IndexKey, SessionIndexRecord)],
    stale_keys: &[IndexKey],
) -> anyhow::Result<()> {
    if records.is_empty() && stale_keys.is_empty() {
        return Ok(());
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    apply_reconciliation_transaction(transaction, records, stale_keys)
}

fn apply_reconciliation_transaction<'r>(
    transaction: Transaction<'_>,
    records: impl IntoIterator<Item = &'r (IndexKey, SessionIndexRecord)>,
    stale_keys: impl IntoIterator<Item = &'r IndexKey>,
) -> anyhow::Result<()> {
    for ((workspace_key, _), record) in records {
        upsert_record(&transaction, &record.summary.path, workspace_key, record)?;
    }
    for (workspace_key, id) in stale_keys {
        transaction.execute(
            "delete from sessions where workspace_key = ?1 and id = ?2",
            params![workspace_key, id],
        )?;
    }
    transaction.commit()?;
    Ok(())
}
