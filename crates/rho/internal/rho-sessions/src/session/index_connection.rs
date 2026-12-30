//! The process-wide session index connection and its durability policy.
//!
//! One cached connection per session root, opened through the shared
//! owner-only SQLite lifecycle (WAL, synchronous=NORMAL, busy timeout).

use std::{
    collections::HashMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock},
};

use rusqlite::Connection;

use super::{migrate_index, paths::RootSpelling, saves::SaveQueue};
use crate::sqlite_support::{OwnerOnlySqlite, ParentDirectoryPrivacy};

pub(in crate::session) fn database_path(session_root: &Path) -> PathBuf {
    session_root.join("index.sqlite3")
}

/// An open session index, with how its rows spell the session root.
#[derive(Clone)]
pub(super) struct OpenIndex {
    pub(super) db: Arc<Mutex<Connection>>,
    /// Reads what `db` committed without waiting for the saves that hold it.
    /// Keep its transactions short: one held open keeps the WAL growing.
    pub(super) reader: Arc<Mutex<Connection>>,
    /// Resolved at open, not after a home symlink might have moved.
    pub(super) spelling: Arc<RootSpelling>,
    pub(super) saves: Arc<SaveQueue>,
}

static INDEX_CONNECTIONS: OnceLock<Mutex<HashMap<PathBuf, OpenIndex>>> = OnceLock::new();

/// The daemon pins its canonical home, but foreground sessions may have
/// recorded other spellings. Keep all those names with the selected handle.
pub(super) struct TranscriptIndex {
    pub(super) db: Arc<Mutex<Connection>>,
    roots: Vec<PathBuf>,
}

impl TranscriptIndex {
    pub(super) fn relative<'p>(&self, path: &'p Path) -> Option<&'p Path> {
        self.roots
            .iter()
            .filter_map(|root| path.strip_prefix(root).ok())
            .min_by_key(|relative| relative.components().count())
    }
}

pub(super) fn cached_index(root: &Path) -> Option<TranscriptIndex> {
    let cache = INDEX_CONNECTIONS.get()?.lock().ok()?;
    let mut roots = vec![root.to_owned()];
    let mut matched = None;
    for (path, index) in cache.iter() {
        if index.spelling.stored_root() == root {
            roots.push(path.parent()?.to_owned());
            matched = Some(&index.db);
        }
    }
    Some(TranscriptIndex {
        db: Arc::clone(matched?),
        roots,
    })
}

/// Fsyncs the index WAL so every commit this process can read is durable.
///
/// Index writes use synchronous=NORMAL, which may lose the newest commits on
/// power loss. Writers of data that transcripts cannot rebuild (titles) and
/// readers that persist a position in the `search_changes` journal (whose
/// sequence numbers a rollback would reuse) call this after their commit or
/// read.
/// Committed frames are either in the WAL or were checkpointed into the
/// database file, which SQLite syncs after each completed checkpoint.
///
/// Takes the caller's guard and releases it before the fsync, so saves on
/// other threads are not blocked behind the flush.
pub(in crate::session) fn sync_committed_writes(
    connection: MutexGuard<'_, Connection>,
) -> anyhow::Result<()> {
    let wal = wal_path(&connection)?;
    drop(connection);
    // Only the WAL may be opened behind SQLite's back: unix SQLite holds no
    // POSIX locks on it, whereas closing a second handle to the database or
    // `-shm` would drop this process's fcntl locks and risk corruption.
    // Windows flushes only handles opened for writing. Never create the file:
    // without a WAL every commit is already in the synced database file.
    match fs::OpenOptions::new().write(true).open(&wal) {
        Ok(file) => Ok(file.sync_data()?),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// The WAL SQLite actually writes. SQLite names it after the database path it
/// resolved, and unix SQLite resolves a symlinked catalog file, so the
/// requested `index.sqlite3-wal` may not be the live WAL.
///
/// Reads the raw filename bytes: `Connection::path` returns `None` for a
/// non-UTF-8 path, which would silently skip the flush.
fn wal_path(connection: &Connection) -> anyhow::Result<PathBuf> {
    let mut file = connection.query_row(
        "select file from pragma_database_list where name = 'main'",
        [],
        |row| Ok(row.get_ref(0)?.as_bytes()?.to_vec()),
    )?;
    anyhow::ensure!(!file.is_empty(), "session index has no database file");
    file.extend_from_slice(b"-wal");
    #[cfg(unix)]
    let wal = {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(file))
    };
    // Windows SQLite reports filenames as UTF-8.
    #[cfg(not(unix))]
    let wal = PathBuf::from(String::from_utf8(file)?);
    Ok(wal)
}

/// The index's connection, for callers that use no paths, or want them as the
/// rows spell them.
pub(in crate::session) fn open_index(
    session_root: &Path,
) -> anyhow::Result<Arc<Mutex<Connection>>> {
    Ok(open_spelled(session_root)?.db)
}

/// The connection for reads, which no save holds. It sees every row whose
/// save has returned.
pub(in crate::session) fn open_index_to_read(
    session_root: &Path,
) -> anyhow::Result<Arc<Mutex<Connection>>> {
    Ok(open_spelled(session_root)?.reader)
}

pub(super) fn open_spelled(session_root: &Path) -> anyhow::Result<OpenIndex> {
    let path = database_path(session_root);
    let connections = INDEX_CONNECTIONS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(cached) = connections
        .lock()
        .expect("session index cache poisoned")
        .get(&path)
    {
        return Ok(cached.clone());
    }
    // Open without holding the cache lock: opening can wait on another
    // process's write lock, and that wait must not stall other index roots.
    //
    // WAL + synchronous=NORMAL (the shared owner-only lifecycle): every
    // snapshot save upserts this row, and a rollback-journal FULL commit costs
    // four fsyncs. NORMAL may drop the latest commits on power loss: listing
    // reconciles rows against transcript stats, and the rest call
    // `sync_committed_writes`.
    let database = OwnerOnlySqlite::open(
        &path,
        ParentDirectoryPrivacy::EnforcePrivate,
        |connection| migrate_index(connection).map_err(IndexOpenError::from_migration),
    )?;
    // Opened now, not when first read, so both are on one file even if
    // another process replaces the index later.
    let reader = database
        .open_write_connection()
        .map_err(IndexOpenError::Sqlite)?;
    reader
        .pragma_update(None, "query_only", true)
        .map_err(IndexOpenError::Sqlite)?;
    let opened = OpenIndex {
        db: Arc::new(Mutex::new(database.into_connection())),
        reader: Arc::new(Mutex::new(reader)),
        // Opening made the root if it was missing, so it resolves by now.
        spelling: Arc::new(RootSpelling::of(session_root)),
        saves: Arc::default(),
    };
    // A racing opener may have won, or the root is open under another name of
    // it. Keep that connection, so every caller shares one: a save waits for
    // it, but loses its row when another holds the write lock too long.
    let mut connections = connections.lock().expect("session index cache poisoned");
    let root = opened.spelling.stored_root();
    let same = |open: &&OpenIndex| open.spelling.stored_root() == root;
    let opened = match connections.values().find(same) {
        Some(open) => OpenIndex {
            spelling: Arc::clone(&opened.spelling),
            ..open.clone()
        },
        None => opened,
    };
    Ok(connections.entry(path).or_insert(opened).clone())
}

/// Open failures. SQLite errors stay a direct `source()` (not transparent) so
/// `is_lock_contention` sees busy/locked codes and the shared open retries.
#[derive(Debug, thiserror::Error)]
enum IndexOpenError {
    #[error("session index I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("session index SQLite operation failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Migration(anyhow::Error),
}

impl IndexOpenError {
    /// Lifts SQLite failures out of migration's `anyhow` so a busy migration
    /// is retried like any other contended open.
    fn from_migration(error: anyhow::Error) -> Self {
        match error.downcast() {
            Ok(sqlite) => Self::Sqlite(sqlite),
            Err(other) => Self::Migration(other),
        }
    }
}

#[cfg(test)]
#[path = "index_connection_tests.rs"]
mod tests;
