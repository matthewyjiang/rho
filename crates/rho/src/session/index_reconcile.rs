//! Brings the index in line with the transcripts on disk.
//!
//! Every session list does this first, in every Rho process that shares the
//! index, and SQLite allows one writer at a time. So the scan, which reads
//! the header of each transcript whose size or time differs from its row's,
//! runs without the write lock, and the lock is taken only to write rows that
//! changed, checking again just those. A session whose saves in this process
//! write its row ([`FollowingRows`]) is not read when its file is ahead: that
//! save's own row write follows.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use rusqlite::{params, Connection, Transaction, TransactionBehavior};

use super::super::{
    lease::{is_held_here, FollowingRows},
    persistence::{
        read_session_cwd, session_dir_in_root, session_file_stats, summarize_session_file,
        workspace_key, SessionUnit,
    },
    SessionIndexRecord, SessionOrigin,
};
use super::{
    indexed_file, indexed_file_from_row, open_spelled, upsert_record, walk::Progress, IndexedFile,
    OpenIndex,
};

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

/// [`reconcile_all_workspaces`], telling `progress` of each session looked at.
pub(super) fn reconcile_all_with_progress(
    session_root: &Path,
    progress: &Progress,
) -> anyhow::Result<()> {
    reconcile(session_root, ReconcileScope::All, progress, || Ok(()))
}

fn reconcile_sessions(session_root: &Path, scope: ReconcileScope) -> anyhow::Result<()> {
    reconcile(session_root, scope, &Progress::new(), || Ok(()))
}

#[cfg(test)]
pub(super) fn reconcile_sessions_with_hook(
    session_root: &Path,
    scope: ReconcileScope,
    before_transaction: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    reconcile(session_root, scope, &Progress::new(), before_transaction)
}

fn reconcile<F>(
    session_root: &Path,
    scope: ReconcileScope,
    progress: &Progress,
    before_transaction: F,
) -> anyhow::Result<()>
where
    F: FnOnce() -> anyhow::Result<()>,
{
    let OpenIndex {
        db: connection,
        reader,
        spelling,
        walks,
        ..
    } = open_spelled(session_root)?;
    let opened_root = session_root;
    // Everything below compares with rows and writes them, so it reads the
    // transcripts under the name rows give the root.
    let session_root = spelling.stored_root();
    if !session_root.is_dir() {
        // The home moved since its index was opened. That is no evidence that
        // its sessions, whose titles and marks only the rows hold, are gone.
        return Ok(());
    }
    let indexed_files = {
        let connection = reader.lock().expect("session index connection poisoned");
        indexed_files_for_scope(&connection, &scope)?
    };

    let following = FollowingRows::now();
    let is_followed = |(workspace, id): &IndexKey| following.contains(opened_root, workspace, id);
    let scanned = scan_sessions(session_root, &scope, &indexed_files, progress, is_followed)?;
    let seen = scanned
        .iter()
        .map(|session| session.key.clone())
        .collect::<HashSet<_>>();
    let mut records = Vec::new();
    for session in scanned {
        let Some(transcript) = session.to_read else {
            continue;
        };
        progress.made();
        if let Ok(record) = summarize_session_file(&transcript.path, &transcript.cwd) {
            if record.summary.cwd == transcript.cwd {
                records.push((session.key, record));
            }
        }
    }
    let refreshed = records.iter().map(|(key, _)| key).collect::<HashSet<_>>();
    let stale_keys = indexed_files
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
    if records.is_empty() && stale_keys.is_empty() {
        if matches!(scope, ReconcileScope::All) {
            walks.compared_all();
        }
        return Ok(());
    }

    before_transaction()?;
    let mut connection = connection
        .lock()
        .expect("session index connection poisoned");
    // IMMEDIATE excludes writers from other Rho processes too. Check again
    // under it, so a stale scan cannot undo a concurrent sync, but only the
    // sessions about to be written: whatever else changed since the scan is
    // the next reconciliation's.
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut upserts = Vec::with_capacity(records.len());
    // The sessions lists lacked, or showed though they were gone.
    let mut mislisted = Vec::new();
    for (key, record) in records {
        let path = &record.summary.path;
        let (file_size, file_mtime) = session_file_stats(path);
        let unchanged = record.file_size == file_size
            && record.file_mtime == file_mtime
            && transcript_matches_workspace(session_root, &key, path, &record.summary.cwd);
        let indexed = indexed_file(&transaction, &key.0, &key.1)?;
        let was_listed = indexed
            .as_ref()
            .is_some_and(|indexed| indexed.message_count > 0);
        let already_synced = indexed.is_some_and(|indexed| {
            indexed.cwd == record.summary.cwd.to_string_lossy()
                && indexed_record_belongs_to_workspace(session_root, &key, &indexed)
                && indexed.is_current(path, file_size, file_mtime)
        });
        if unchanged && !already_synced {
            let summary = &record.summary;
            if !was_listed
                && summary.has_messages()
                && summary.origin.is_none_or(SessionOrigin::is_person_facing)
            {
                mislisted.push(key.clone());
            }
            upserts.push((key, record));
        }
    }
    let on_disk = sessions_on_disk(session_root, &stale_keys)?;
    let mut deletes = Vec::with_capacity(stale_keys.len());
    for key in stale_keys {
        let scanned_row = &indexed_files[&key];
        let still_stale = !on_disk.contains(&key)
            || !indexed_record_belongs_to_workspace(session_root, &key, scanned_row);
        if still_stale && indexed_file(&transaction, &key.0, &key.1)?.as_ref() == Some(scanned_row)
        {
            if scanned_row.message_count > 0 {
                mislisted.push(key.clone());
            }
            deletes.push(key);
        }
    }

    apply_reconciliation_transaction(transaction, &upserts, &deletes)?;
    drop(connection);
    // A row of a session in use here is about to be written, or removed, by
    // that use. Telling of it, or of rows that only fell behind, would never
    // end while sessions save: each notice brings a list, and that a walk.
    if mislisted
        .iter()
        .any(|(workspace, id)| !is_held_here(opened_root, workspace, id))
    {
        walks.found_mislisted();
    }
    if matches!(scope, ReconcileScope::All) {
        walks.compared_all();
    }
    Ok(())
}

fn scan_sessions(
    session_root: &Path,
    scope: &ReconcileScope,
    indexed_files: &HashMap<IndexKey, IndexedFile>,
    progress: &Progress,
    is_followed: impl Fn(&IndexKey) -> bool,
) -> anyhow::Result<Vec<ScannedSession>> {
    let mut scanned = Vec::new();
    let is_current = |key: &IndexKey, transcript: &Path| {
        progress.made();
        indexed_files.get(key).is_some_and(|indexed| {
            let (file_size, file_mtime) = session_file_stats(transcript);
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
                let workspace_dir = entry?.path();
                if !workspace_dir.is_dir() {
                    continue;
                }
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
            |_, _| false,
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
    is_current: impl Fn(&IndexKey, &Path) -> bool,
    scanned: &mut Vec<ScannedSession>,
) -> anyhow::Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let Some(unit) = SessionUnit::from_path(&path) else {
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
        if is_current(&key, &transcript) {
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

fn apply_reconciliation_transaction(
    transaction: Transaction<'_>,
    records: &[(IndexKey, SessionIndexRecord)],
    stale_keys: &[IndexKey],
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
