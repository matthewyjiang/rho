//! Brings the index in line with the transcripts on disk.
//!
//! A daemon does this behind its session lists and searches, and
//! `rho sessions list` and deletes do it first, in every Rho process that
//! shares the index, and SQLite allows one writer at a time. So the scan,
//! which reads the header of each transcript whose size or time differs from
//! its row's, runs without the write lock, and the lock is taken only to write
//! rows that changed, checking again just those. A session whose saves in this
//! process write its row ([`FollowingRows`]) is not read when its file is
//! ahead: that save's own row write follows.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::Instant,
};

use rusqlite::{params, Connection, Transaction, TransactionBehavior};

use super::super::{
    lease::FollowingRows,
    persistence::{
        read_session_cwd, session_dir_in_root, session_file_stats, summarize_session_file,
        workspace_key, SessionUnit,
    },
    SessionIndexRecord, SessionSummary,
};
use super::{
    indexed_file, indexed_file_from_row, open_spelled, upsert_record, IndexedFile, OpenIndex,
};

/// How many rows one transaction writes, for a save waits for all of it. More
/// outgrow the connection's page cache, and SQLite then writes pages again
/// under the lock, each time waiting for a busy disk.
const BATCH: usize = 20;

pub(in crate::session) fn sync_workspace(session_root: &Path, cwd: &Path) -> anyhow::Result<()> {
    reconcile_sessions(
        session_root,
        ReconcileScope::Workspace {
            workspace_key: workspace_key(cwd),
        },
    )
}

pub(in crate::session) fn reconcile_all_workspaces(session_root: &Path) -> anyhow::Result<()> {
    reconcile_sessions(session_root, ReconcileScope::All)?;
    let index = open_spelled(session_root)?;
    let root = index.spelling.stored_root();
    if root.is_dir() && !is_filled(&index)? {
        let connection = index.db.lock().expect("session index connection poisoned");
        connection.execute("insert or ignore into filled values (?1)", [root.to_str()])?;
    }
    Ok(())
}

/// [`reconcile_all_workspaces`] for an index not filled yet, once for all who
/// ask meanwhile; whether this did it.
pub(in crate::session) fn fill(session_root: &Path) -> anyhow::Result<bool> {
    static FILLING: Mutex<()> = Mutex::new(());
    let _filling = FILLING.lock().unwrap_or_else(PoisonError::into_inner);
    let is_new = !is_filled(&open_spelled(session_root)?)?;
    if is_new {
        reconcile_all_workspaces(session_root)?;
    }
    Ok(is_new)
}

/// Whether every session saved under this root was in the index once. One just
/// made, or copied here with its home, has rows and still lacks most.
pub(super) fn is_filled(index: &OpenIndex) -> rusqlite::Result<bool> {
    let root = index.spelling.stored_root().to_str();
    let connection = index
        .reader
        .lock()
        .expect("session index connection poisoned");
    let mut statement =
        connection.prepare_cached("select exists(select 1 from filled where root = ?1)")?;
    statement.query_row([root], |row| row.get(0))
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
    let OpenIndex {
        db: connection,
        reader,
        spelling,
        ..
    } = open_spelled(session_root)?;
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
    let scanned = scan_sessions(session_root, &scope, &indexed_files, |(workspace, id)| {
        following.contains(session_root, workspace, id)
    })?;
    let seen = scanned
        .iter()
        .map(|session| session.key.clone())
        .collect::<HashSet<_>>();
    let mut records = Vec::new();
    for session in scanned {
        let Some(transcript) = session.to_read else {
            continue;
        };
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

    let mut before_transaction = Some(before_transaction);
    let mut records = records.into_iter();
    // A row holds the title and mark, which its transcript may not.
    let mut stale_keys = stale_keys
        .into_iter()
        .filter(|key| !is_unreadable(Path::new(&indexed_files[key].path)));
    loop {
        let mut records: Vec<_> = records.by_ref().take(BATCH).collect();
        let stale_keys: HashSet<_> = stale_keys.by_ref().take(BATCH).collect();
        // Most find nothing to write. They must not wait for, or make others
        // wait for, the one write lock every Rho process shares.
        if records.is_empty() && stale_keys.is_empty() {
            return Ok(());
        }
        // Read before the lock: on a slow disk every save would wait for these.
        records.retain(|(key, record)| {
            let SessionSummary { path, cwd, .. } = &record.summary;
            transcript_matches_workspace(session_root, key, path, cwd)
        });
        let row_file = |key: &IndexKey| session_file_stats(Path::new(&indexed_files[key].path));
        let files: HashMap<_, _> = stale_keys.iter().map(|key| (key, row_file(key))).collect();
        let on_disk = sessions_on_disk(session_root, &stale_keys)?;
        if let Some(before_transaction) = before_transaction.take() {
            before_transaction()?;
        }
        let mut connection = connection
            .lock()
            .expect("session index connection poisoned");
        // IMMEDIATE excludes writers from other Rho processes too. Check again
        // under it, so a stale scan cannot undo a concurrent sync, but only the
        // sessions about to be written: whatever else changed since the scan is
        // the next reconciliation's.
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let locked = Instant::now();
        let mut upserts = Vec::with_capacity(records.len());
        for (key, record) in records {
            let path = &record.summary.path;
            let (file_size, file_mtime) = session_file_stats(path);
            let write = match indexed_file(&transaction, &key.0, &key.1)? {
                // Even an older record: a session that grows during every read
                // would otherwise never be listed. But not one deleted since,
                // whose text must not come back.
                None => file_size.is_some(),
                Some(indexed) => {
                    let unchanged =
                        record.file_size == file_size && record.file_mtime == file_mtime;
                    let already_synced = indexed.cwd == record.summary.cwd.to_string_lossy()
                        && indexed_record_belongs_to_workspace(session_root, &key, &indexed)
                        && indexed.is_current(path, file_size, file_mtime);
                    unchanged && !already_synced
                }
            };
            if write {
                upserts.push((key, record));
            }
        }
        let mut deletes = Vec::with_capacity(stale_keys.len());
        for key in &stale_keys {
            let scanned_row = &indexed_files[key];
            let still_stale = !on_disk.contains(key) && files[key] == row_file(key)
                || !indexed_record_belongs_to_workspace(session_root, key, scanned_row);
            if still_stale
                && indexed_file(&transaction, &key.0, &key.1)?.as_ref() == Some(scanned_row)
            {
                deletes.push(key.clone());
            }
        }
        // Rows name one root. A home that moved away and back must be filled anew.
        transaction.execute(
            "delete from filled where root <> ?1",
            [session_root.to_str()],
        )?;
        apply_reconciliation_transaction(transaction, &upserts, &deletes)?;
        drop(connection);
        // A save elsewhere asks for the lock now and then, so it would miss a
        // short gap, and after `BUSY_TIMEOUT` its row is lost.
        std::thread::sleep(locked.elapsed());
    }
}

fn scan_sessions(
    session_root: &Path,
    scope: &ReconcileScope,
    indexed_files: &HashMap<IndexKey, IndexedFile>,
    is_followed: impl Fn(&IndexKey) -> bool,
) -> anyhow::Result<Vec<ScannedSession>> {
    let mut scanned = Vec::new();
    let is_current = |key: &IndexKey, transcript: &Path| {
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
                let read = scan_workspace_dir(
                    &workspace_dir,
                    &workspace_key,
                    |_| true,
                    is_current,
                    &mut scanned,
                );
                // One folder must not keep the others from being listed.
                if let Err(error) = read {
                    tracing::warn!(target: "rho_coding_agent::session::index::reconcile", "could not read the sessions of {workspace_key}: {error:#}");
                }
            }
        }
    }
    Ok(scanned)
}

/// Whether something other than its absence keeps `transcript` from being read.
fn is_unreadable(transcript: &Path) -> bool {
    fs::File::open(transcript)
        .is_err_and(|error| !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory))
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
        let Ok(cwd) = header_cwd(&transcript) else {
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
                        added_dirs, agent_starter, effective_format_version, message_count,
                        last_user_message
                 from sessions where workspace_key = ?1",
            )?;
            let rows = statement.query_map(params![workspace_key], indexed_file_from_row)?;
            rows.collect()
        }
        ReconcileScope::All => {
            let mut statement = connection.prepare(
                "select workspace_key, id, cwd, path, file_size, file_mtime,
                        added_dirs, agent_starter, effective_format_version, message_count,
                        last_user_message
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
        && header_cwd(path).is_ok_and(|cwd| cwd == expected_cwd)
}

/// [`read_session_cwd`], which can wait for the disk: not under a connection's
/// lock.
fn header_cwd(path: &Path) -> anyhow::Result<PathBuf> {
    #[cfg(test)]
    super::before_file_check();
    read_session_cwd(path)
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
