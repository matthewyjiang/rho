//! Owner-only SQLite files and the shared open / migrate / write lifecycle.

use std::{
    fs::{self, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

use rho_sdk::CancellationToken;
use rusqlite::{Connection, ErrorCode, OpenFlags, Transaction, TransactionBehavior};

pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) enum ParentDirectoryPrivacy {
    PreserveExisting,
    EnforcePrivate,
}

/// A private on-disk SQLite file and the one write connection this handle
/// keeps open to it. Clones share that connection.
///
/// Keeping the writer open is what makes a write cost one transaction: a fresh
/// connection per write re-read the schema, re-created the WAL and shared-memory
/// index, and checkpointed the WAL on close. Independent processes still write
/// concurrently: WAL mode and [`BUSY_TIMEOUT`] serialize writers per
/// transaction, not per connection.
///
/// Durability matches the session index: with WAL and synchronous=NORMAL, a
/// commit survives a process crash, but power loss may drop the newest commits
/// until the next checkpoint. The per-write close used to checkpoint (and
/// fsync) every commit.
#[derive(Clone, Debug)]
pub(crate) struct OwnerOnlySqlite {
    path: PathBuf,
    writer: Arc<Mutex<Connection>>,
}

impl OwnerOnlySqlite {
    pub(crate) fn open<E>(
        path: impl Into<PathBuf>,
        parent_privacy: ParentDirectoryPrivacy,
        migrate: impl FnMut(&mut Connection) -> Result<(), E>,
    ) -> Result<Self, E>
    where
        E: From<std::io::Error> + From<rusqlite::Error> + std::error::Error + 'static,
    {
        let path = path.into();
        prepare_parent_directory(&path, parent_privacy)?;
        prepare_database_file(&path)?;
        let writer = initialize(&path, migrate)?;
        Ok(Self {
            path,
            writer: Arc::new(Mutex::new(writer)),
        })
    }

    pub(crate) fn open_existing<E>(
        path: impl Into<PathBuf>,
        parent_privacy: ParentDirectoryPrivacy,
        migrate: impl FnMut(&mut Connection) -> Result<(), E>,
    ) -> Result<Option<Self>, E>
    where
        E: From<std::io::Error> + From<rusqlite::Error> + std::error::Error + 'static,
    {
        let path = path.into();
        if !path.is_file() {
            return Ok(None);
        }
        Self::open(path, parent_privacy, migrate).map(Some)
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Opens an additional connection, for reads that should not hold the
    /// shared writer.
    pub(crate) fn open_write_connection(&self) -> Result<Connection, rusqlite::Error> {
        connect(&self.path)
    }

    /// The shared write connection, for a writer with transactions of its own.
    pub(crate) fn writer(&self) -> &Mutex<Connection> {
        &self.writer
    }

    /// Hands the write connection to a caller that manages its own sharing.
    /// Only for a handle fresh from [`Self::open`], before any clone.
    pub(crate) fn into_connection(self) -> Connection {
        Arc::try_unwrap(self.writer)
            .expect("a fresh OwnerOnlySqlite has no clones")
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `f` in an immediate transaction on the shared write connection.
    pub(crate) fn with_immediate_transaction<T, E>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<std::io::Error> + From<rusqlite::Error>,
    {
        // A panic inside `f` drops its transaction, which rolls back, so a
        // poisoned writer is normally idle. That drop ignores a failed
        // ROLLBACK, which would leave this long-lived connection holding the
        // write lock; end any such leftover transaction before starting one.
        let mut connection = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        if !connection.is_autocommit() {
            connection.execute_batch("ROLLBACK")?;
        }
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = f(&transaction)?;
        transaction.commit()?;
        // No sidecar chmod here: `initialize` made the WAL and shared-memory
        // files private, and they persist while this connection is open.
        Ok(value)
    }
}

fn connect(path: &Path) -> Result<Connection, rusqlite::Error> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    // Overwrite what is deleted or changed, which holds people's text.
    connection.pragma_update(None, "secure_delete", true)?;
    // sqlite's default page cache is 2 MB per connection (cache_size
    // -2000). These stores live for the whole process and touch a
    // handful of pages per write, so cap the cache at 512 KB.
    connection.pragma_update(None, "cache_size", -512)?;
    Ok(connection)
}

/// How long [`empty_log`] waits for readers and writers. Not a measurement:
/// its caller tries again.
const EMPTY_LOG_TIMEOUT: Duration = Duration::from_millis(250);

/// Moves the write-ahead log of the database at `path` into it and empties
/// the log; `false` while another connection holds that up.
pub(crate) fn empty_log(path: &Path) -> Result<bool, rusqlite::Error> {
    // One of its own, so nobody waits for a shared one meanwhile.
    let connection = connect(path)?;
    connection.busy_timeout(EMPTY_LOG_TIMEOUT)?;
    let is_held_up: bool =
        connection.query_row("pragma wal_checkpoint(truncate)", [], |row| row.get(0))?;
    Ok(!is_held_up)
}

/// Writes the commits in the write-ahead log of the database at `path` to the
/// disk itself. Those no longer in the log are there already.
pub(crate) fn sync_log(path: &Path) -> std::io::Result<()> {
    // SQLite names the log after the file a link leads to. Only the log may be
    // opened beside it: closing another file of a database drops its locks.
    let mut log = fs::canonicalize(path)?.into_os_string();
    log.push("-wal");
    // Windows flushes only a file opened for writing.
    match fs::OpenOptions::new().write(true).open(log) {
        Ok(log) => log.sync_data(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// How many steps of SQLite's machine pass between two looks at whether to
/// stop a [`vacuum`]: a few for each row, so far under a second.
const VACUUM_CHECK_STEPS: i32 = 10_000;

/// Fails when the disk has too little free for a [`vacuum`] of the database at
/// `path`.
pub(crate) fn check_room_to_vacuum(path: &Path) -> anyhow::Result<()> {
    // The new database is written to a temporary file, then to the log.
    let size = fs::metadata(path)?.len();
    let own = path.parent().unwrap_or(path).to_owned();
    for (folder, needed) in [(own, size * 2), (temporary_folder(), size)] {
        let free = fs2::available_space(&folder)?;
        anyhow::ensure!(
            free > needed,
            "rewriting {} takes {} MB free in {}, which has {} MB",
            path.display(),
            needed / 1_000_000,
            folder.display(),
            free / 1_000_000
        );
    }
    Ok(())
}

/// Rewrites the database at `path` without its free space, unless `stopping`
/// ends it first, which leaves it as it was.
pub(crate) fn vacuum(path: &Path, stopping: &CancellationToken) -> Result<(), rusqlite::Error> {
    let mut connection = connect(path)?;
    let stopping = stopping.clone();
    connection.progress_handler(VACUUM_CHECK_STEPS, Some(move || stopping.is_cancelled()))?;
    connection.execute_batch("vacuum")
}

/// Where SQLite writes a temporary file.
fn temporary_folder() -> PathBuf {
    #[cfg(unix)]
    {
        let set = ["SQLITE_TMPDIR", "TMPDIR"].into_iter();
        let set = set.filter_map(std::env::var_os).map(PathBuf::from);
        let known = [PathBuf::from("/var/tmp"), PathBuf::from("/tmp")];
        if let Some(folder) = set.chain(known).find(|folder| folder.is_dir()) {
            return folder;
        }
    }
    std::env::temp_dir()
}

/// Opens the write connection, enables WAL, and migrates, retrying while
/// another process holds the write lock.
fn initialize<E>(
    path: &Path,
    mut migrate: impl FnMut(&mut Connection) -> Result<(), E>,
) -> Result<Connection, E>
where
    E: From<std::io::Error> + From<rusqlite::Error> + std::error::Error + 'static,
{
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        let result = connect(path).map_err(E::from).and_then(|mut connection| {
            connection.pragma_update(None, "journal_mode", "WAL")?;
            set_sidecar_permissions(path)?;
            migrate(&mut connection)?;
            set_sidecar_permissions(path)?;
            Ok(connection)
        });
        match result {
            Err(error) if is_lock_contention(&error) && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

/// The extended SQLite result code in `error`'s chain, such as 517 for
/// `SQLITE_BUSY_SNAPSHOT`, whose message is the same as 5's, `SQLITE_BUSY`.
pub(crate) fn extended_code(error: &anyhow::Error) -> Option<i32> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<rusqlite::Error>())
        .and_then(rusqlite::Error::sqlite_error)
        .map(|failure| failure.extended_code.get())
}

pub(crate) fn is_lock_contention(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(err) = current {
        if let Some(rusqlite::Error::SqliteFailure(details, _)) =
            err.downcast_ref::<rusqlite::Error>()
        {
            if matches!(
                details.code,
                ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked
            ) {
                return true;
            }
        }
        current = err.source();
    }
    false
}

fn prepare_parent_directory(
    path: &Path,
    privacy: ParentDirectoryPrivacy,
) -> Result<(), std::io::Error> {
    let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Ok(());
    };

    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(parent)?;

    if matches!(privacy, ParentDirectoryPrivacy::EnforcePrivate) {
        set_private_directory_permissions(parent)?;
    }
    Ok(())
}

fn prepare_database_file(path: &Path) -> Result<(), std::io::Error> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    set_private_file_permissions(path)
}

fn set_private_directory_permissions(path: &Path) -> Result<(), std::io::Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(crate) fn set_private_file_permissions(path: &Path) -> Result<(), std::io::Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Makes the WAL and shared-memory files of the database at `path` private.
///
/// Another connection deletes both when it is the last to close, at any moment
/// until this caller has one open, so a missing file is fine. Checking for it
/// first would not help: it can go between the check and the change.
pub(crate) fn set_sidecar_permissions(path: &Path) -> Result<(), std::io::Error> {
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        let sidecar = PathBuf::from(sidecar);
        match set_private_file_permissions(&sidecar) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::ffi;

    fn sqlite_failure(code: i32) -> rusqlite::Error {
        rusqlite::Error::SqliteFailure(ffi::Error::new(code), None)
    }

    // Covers: busy and locked codes are contention; other sqlite errors are not.
    // Owner: sqlite support
    #[test]
    fn lock_contention_detects_busy_and_locked() {
        assert!(super::is_lock_contention(&sqlite_failure(ffi::SQLITE_BUSY)));
        assert!(super::is_lock_contention(&sqlite_failure(
            ffi::SQLITE_LOCKED
        )));
        assert!(!super::is_lock_contention(&sqlite_failure(
            ffi::SQLITE_CONSTRAINT
        )));
    }

    // Covers: the daemon's log tells a snapshot conflict, which never waits,
    // from a write lock held past the busy timeout.
    // Owner: sqlite support
    #[test]
    fn extended_code_is_found_under_context() {
        let busy_snapshot = sqlite_failure(517);
        let error = anyhow::Error::new(busy_snapshot).context("could not list");
        assert_eq!(super::extended_code(&error), Some(517));
        assert_eq!(super::extended_code(&anyhow::anyhow!("not sqlite")), None);
    }
}
