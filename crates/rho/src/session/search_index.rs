//! Rebuildable derived index. Source transcripts are only ever opened for read.
//! Bootstrap and explicit reconciliation discover files. Normal calls consume
//! catalog invalidations and only stat/reparse changed files. Each file is
//! read before its own transaction, which writes the rows that differ, so a
//! long bootstrap shows what it has read so far, and a failed or cancelled
//! refresh never a half-read file.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError},
    time::{Duration, Instant, UNIX_EPOCH},
};

use rho_protocol::SearchLocation;
use rho_sdk::CancellationToken;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    paths::{BotPlace, BotRoot},
    sqlite_support::{is_lock_contention, OwnerOnlySqlite, ParentDirectoryPrivacy, BUSY_TIMEOUT},
    tools::todo::RESTATEMENT_TITLE,
};

use super::{
    folder_check::{self, Presence},
    index::RootSpelling,
    layout::{self, SessionUnit},
    loaded_history::active_display_from_tree,
    search_evidence::{self, Evidence},
    tree::{ProjectedMessage, SessionTree},
    workspace_scope::Workspace,
    SessionOrigin,
};

/// Names where a client's replay shows each of a session's display rows,
/// one per row (`app::session_events::row_locations`), which the index
/// keeps with each row's evidence. Callers pass it in, so the session store
/// does not reach into the app's replay.
pub(crate) type Locate = fn(&[ProjectedMessage]) -> Vec<Option<SearchLocation>>;

#[cfg(test)]
#[path = "search_index_tests.rs"]
mod tests;

#[derive(Default, Debug, Serialize, Deserialize)]
pub(crate) struct Refresh {
    pub reconciled: bool,
    pub files_checked: usize,
    pub files_updated: usize,
    pub bytes_read: u64,
    pub skipped_files: usize,
    pub omitted_records: usize,
    /// Another refresh kept the index busy, so what it holds may be behind.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub may_miss_recent: bool,
    /// The index has not read every transcript yet, so a search may miss
    /// matches.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub indexing: bool,
}

pub(super) fn database_path(root: &Path) -> PathBuf {
    root.join("search.sqlite3")
}

/// Session root `root`'s search index, or `None` before the first search.
pub(super) fn open_existing(root: &Path) -> anyhow::Result<Option<Connection>> {
    match database_path(root).try_exists()? {
        true => open(root).map(Some),
        false => Ok(None),
    }
}

/// Drops the transcript at `path` with its text, if it `is_gone` still when
/// nothing else can write; whether it did. Its words stay in the full-text
/// index until [`merge_words`].
pub(super) fn forget(
    connection: &mut Connection,
    path: &str,
    is_gone: impl FnOnce() -> bool,
) -> rusqlite::Result<bool> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !is_gone() {
        return Ok(false);
    }
    transaction.execute("delete from pending where path=?1", [path])?;
    transaction.execute("delete from files where path=?1", [path])?;
    transaction.commit()?;
    Ok(true)
}

/// How many pages one step of [`merge_words`] writes. On an index of 4.1 GB
/// a step took 0.3 s at the most.
pub(super) const MERGE_PAGES: i64 = 500;

/// Merges the full-text index into one segment, which holds no word of a
/// deleted row, a step of `pages` at a time. Calls `between_steps` after
/// each, which others can write in, and ends when it fails; the next call
/// then goes on. An index of no more pages than a step is written anew
/// instead, which leaves no such word either.
pub(super) fn merge_words(
    connection: &Connection,
    pages: i64,
    mut between_steps: impl FnMut() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let start = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    // From how many segments on a step merges a level. With the default of 4,
    // 2 or 3 that others wrote meanwhile hide the unfinished merge, and a step
    // finds nothing to do.
    configure(&start, "usermerge", 2)?;
    // Or others would go on with the merge as they write, many steps at once.
    configure(&start, "automerge", 0)?;
    // FTS5 marks a deleted word by writing it again. It drops the marks only
    // in a merge into the topmost level of segments. A merge of all goes to a
    // new topmost level if segments are on two levels; from one it goes to
    // the next, which may be below that. So move some up, and write new ones
    // below them.
    write_nothing(&start)?;
    merge_step(&start, /*pages*/ 1)?;
    // A small index can't be brought there, as FTS5 moves small segments back
    // to one level. Only now: that step may have made it small. FTS5 keeps
    // each page of the index as a row of this table of its own.
    let is_small = start.query_row(
        "select not exists(select 1 from evidence_fts_data limit 1 offset ?1)",
        [pages],
        |row| row.get(0),
    )?;
    if is_small {
        start.execute(
            "insert into evidence_fts(evidence_fts) values('rebuild')",
            [],
        )?;
        configure(&start, "automerge", AUTOMERGE)?;
        return Ok(start.commit()?);
    }
    write_nothing(&start)?;
    // Negative takes every segment into the merge.
    merge_step(&start, -pages)?;
    start.commit()?;
    loop {
        between_steps()?;
        match merge_step(connection, pages) {
            Ok(true) => {}
            Ok(false) => return Ok(configure(connection, "automerge", AUTOMERGE)?),
            // Goes on where it is: a new merge would write it all again.
            Err(error) if is_lock_contention(&error) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

/// From how many segments of a level on a write merges them: FTS5's default.
const AUTOMERGE: i64 = 4;

/// Sets `option` of the full-text index, which the database keeps, or gives
/// it the command of that name.
fn configure(connection: &Connection, option: &str, value: i64) -> rusqlite::Result<()> {
    connection.execute(
        "insert into evidence_fts(evidence_fts,rank) values(?1,?2)",
        params![option, value],
    )?;
    Ok(())
}

/// Writes new segments to the full-text index that add nothing to it.
fn write_nothing(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "insert into evidence_fts(rowid,text) values(0,'x');
         insert into evidence_fts(evidence_fts,rowid,text) values('delete',0,'x');",
    )
}

/// Has the full-text index merge up to `pages`; whether it found any to.
fn merge_step(connection: &Connection, pages: i64) -> rusqlite::Result<bool> {
    let before = connection.total_changes();
    configure(connection, "merge", pages)?;
    // How FTS5 says so.
    Ok(connection.total_changes() - before >= 2)
}

/// Opens session root `root`'s search index, creating, upgrading or
/// rebuilding it when it has no tables of this build's schema.
pub(crate) fn open(root: &Path) -> anyhow::Result<Connection> {
    let path = database_path(root);
    for database in [&path, &super::index::database_path(root)] {
        anyhow::ensure!(
            !fs::symlink_metadata(database).is_ok_and(|meta| meta.file_type().is_symlink()),
            "refusing a symlinked sessions index"
        );
    }
    let database = OwnerOnlySqlite::open(path, ParentDirectoryPrivacy::EnforcePrivate, migrate)?;
    // `migrate` enabled the connection-local foreign_keys pragma on this
    // same connection.
    Ok(database.into_connection())
}

const SCHEMA_VERSION: u32 = 10;

#[derive(Debug, thiserror::Error)]
enum OpenError {
    #[error("sessions search I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("sessions search SQLite operation failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("unsupported sessions search schema {0}; this build supports schema {SCHEMA_VERSION}")]
    UnsupportedSchema(u32),
}

fn migrate(connection: &mut Connection) -> Result<(), OpenError> {
    connection.pragma_update(None, "foreign_keys", true)?;
    // Versions only rise, so a current one needs no lock: an opener must not
    // wait on a refresh's write.
    let version: u32 = connection.query_row("pragma user_version", [], |row| row.get(0))?;
    if version == SCHEMA_VERSION {
        return Ok(());
    }
    // Serialize the version decision with invalidation. Another opener may have
    // already migrated and rebuilt the cache while this connection was waiting.
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let version: u32 = transaction.query_row("pragma user_version", [], |row| row.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(OpenError::UnsupportedSchema(version));
    }
    if version == SCHEMA_VERSION {
        return Ok(());
    }
    if matches!(version, 7..=9) && SCHEMA_VERSION == 10 {
        // Version 7 knew no bots; version 8 knew only the legacy folder.
        // Hide possible bot rows until refresh reclassifies them. Version 8
        // readers must not interpret a named channel as the legacy bot's.
        // Version 9 held checklist restatements as a person's messages.
        if version == 7 {
            transaction.execute_batch(
                r"alter table files add column bot text;
                  update files set person_facing=0, stamp='' where cwd||'/' glob '*[/\]bot[/\]*';",
            )?;
        }
        if version < 9 {
            transaction.execute_batch(
                r"update files set person_facing=0, stamp='' where cwd||'/' glob '*[/\]bots[/\]*';",
            )?;
        }
        transaction.execute(
            "update files set stamp='' where key in (
                 select e.session from evidence_fts join evidence e on e.rowid=evidence_fts.rowid
                 where evidence_fts match ?1 and e.role='user')",
            [format!("\"{RESTATEMENT_TITLE}\"")],
        )?;
        transaction.execute(
            "insert or replace into pending(path,attempts)
                 select path,0 from files where stamp=''",
            [],
        )?;
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        transaction.commit()?;
        return Ok(());
    }
    if version > 0 {
        // The index is derived, so an older layout is dropped and rebuilt
        // with current extraction rather than migrated. Version 1 anchors
        // identified positions without binding their contents; version 2
        // indexed the sessions tool's own calls and results; version 3 did
        // not mark the sessions person-facing scopes leave out; version 4
        // held evidence from format 1-3 sessions, which no longer open;
        // version 5 held every branch's evidence, without where replay
        // shows it or when it was saved; version 6 kept no count of a
        // pending transcript's failed reads.
        transaction.execute_batch(
            "drop trigger if exists evidence_insert;
             drop trigger if exists evidence_delete;
             drop table if exists evidence_fts;
             drop table if exists evidence;
             drop table if exists pending;
             drop table if exists cursor;
             drop table if exists files;",
        )?;
    }
    transaction.execute_batch(
        "create table files (
             key text primary key, path text not null, id text not null,
             cwd text not null, worktree text not null, repo text not null,
             size integer not null, stamp text not null, omitted integer not null,
             person_facing integer not null, bot text);
         create index files_repo on files(repo);
         create unique index files_path on files(path);
         create index files_worktree on files(worktree);
         create table cursor (identity text not null, seq integer not null);
         create table pending (path text primary key, attempts integer not null);
         create table evidence (
             rowid integer primary key, session text not null references files(key) on delete cascade,
             anchor text not null, role text not null, text text not null,
             omitted integer not null, at_kind text, at_id text, saved_at integer,
             unique(session, anchor));
         create index evidence_session_order on evidence(session,rowid);
         create virtual table evidence_fts using fts5(
             text, content='evidence', content_rowid='rowid', tokenize='porter unicode61');
         create trigger evidence_insert after insert on evidence begin
             insert into evidence_fts(rowid,text) values(new.rowid,new.text);
         end;
         create trigger evidence_delete after delete on evidence begin
             insert into evidence_fts(evidence_fts,rowid,text) values('delete',old.rowid,old.text);
         end;",
    )?;
    transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    transaction.commit()?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: String,
}

impl Stamp {
    fn read(path: &Path) -> anyhow::Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        anyhow::ensure!(
            metadata.is_file(),
            "session transcript is not a regular file"
        );
        Ok(Self {
            size: metadata.len(),
            modified: metadata
                .modified()?
                .duration_since(UNIX_EPOCH)?
                .as_nanos()
                .to_string(),
        })
    }
}

struct IndexedFile {
    stamp: Stamp,
    cwd: PathBuf,
    workspace: Workspace,
}

impl IndexedFile {
    fn find(connection: &Connection, path: &str) -> rusqlite::Result<Option<Self>> {
        connection
            .query_row(
                "select size,stamp,cwd,worktree,repo from files where path=?1",
                [path],
                |row| {
                    Ok(Self {
                        stamp: Stamp {
                            size: row.get(0)?,
                            modified: row.get(1)?,
                        },
                        cwd: PathBuf::from(row.get::<_, String>(2)?),
                        workspace: Workspace {
                            worktree: PathBuf::from(row.get::<_, String>(3)?),
                            repo: PathBuf::from(row.get::<_, String>(4)?),
                        },
                    })
                },
            )
            .optional()
    }
}

/// The scope of a session, and whether its folder's disk answered. One that
/// didn't leaves a guess, to resolve again on the next refresh.
struct Scope {
    workspace: Workspace,
    answered: bool,
}

/// Retain known scope when the original cwd cannot be resolved. Walking its
/// surviving ancestors could otherwise assign a deleted worktree to another repo.
/// So is that of one whose disk doesn't answer; with no known scope it is its
/// own until then. The look is bounded, as other searches wait for this
/// refresh's turn.
fn resolve_scope(cwd: &Path, indexed: Option<&IndexedFile>) -> Scope {
    let presence = folder_check::look([cwd]).presence(cwd);
    let known = indexed.filter(|indexed| indexed.cwd == cwd);
    let workspace = match (presence, known) {
        (Presence::Here, _) | (Presence::Gone, None) => Workspace::resolve(cwd),
        (Presence::Gone | Presence::Unknown, Some(indexed)) => indexed.workspace.clone(),
        (Presence::Unknown, None) => Workspace {
            worktree: cwd.to_path_buf(),
            repo: cwd.to_path_buf(),
        },
    };
    Scope {
        workspace,
        answered: presence != Presence::Unknown,
    }
}

/// The first and last indexed paths, which stand for all of them: a path
/// between two under the root is under it too.
const PATH_ENDS_SQL: &str = "select (select min(path) from files),(select max(path) from files)";

const OMITTED_SQL: &str = "select coalesce(sum(omitted),0) from files where omitted>0";

/// Brings the index up to date with the session catalog's journal, or with
/// every transcript on disk when `reconcile` or when the index has never
/// finished a refresh. Missing files are removed, including FTS rows. Each
/// file commits on its own, and the journal cursor only once every file
/// has, so an interrupted refresh resumes where it stopped: files it
/// indexed keep their stamps and are not read again. After the last
/// commit, a best-effort `VACUUM` reclaims space left by deletes.
///
/// Paths are indexed as the catalog's rows spell them, whichever name of the
/// root this process was given. Any indexed under another is a reason to
/// reconcile.
pub(crate) fn refresh(
    connection: &mut Connection,
    root: &Path,
    reconcile: bool,
    locate: Locate,
    cancellation: &CancellationToken,
) -> anyhow::Result<Refresh> {
    let spelling = RootSpelling::of(root);
    // Before the cursor is read, so one that waited finds what the refresh
    // before it did.
    let turns = turns_of(spelling.stored_root());
    let _turn = take_turn(&turns, BUSY_TIMEOUT, cancellation)?;
    let cursor = connection
        .query_row("select identity,seq from cursor", [], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .optional()?;
    let changes = super::search_journal::since(root, cursor.as_ref().map_or(0, |(_, seq)| *seq))?;
    let root = spelling.stored_root();
    let named = |table: &str| {
        connection
            .prepare(&format!("select path from {table}"))?
            .query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?
            .collect::<rusqlite::Result<BTreeSet<_>>>()
    };
    let ends: [Option<String>; 2] =
        connection.query_row(PATH_ENDS_SQL, [], |row| Ok([row.get(0)?, row.get(1)?]))?;
    let ends: Vec<_> = ends.into_iter().flatten().map(PathBuf::from).collect();
    let mut paths: BTreeSet<PathBuf> = changes.paths.into_iter().collect();
    paths.extend(named("pending")?);
    // A path under another name of the root, which an older Rho wrote, is
    // dropped, and may be all that names its transcript. Compared as text, as
    // the tables hold it.
    let root_text = root.to_string_lossy().into_owned();
    let is_outside = |path: &PathBuf| !path.starts_with(&root_text);
    let reconcile = reconcile
        || ends.iter().chain(&paths).any(is_outside)
        || cursor
            .as_ref()
            .is_none_or(|(identity, seq)| identity != &changes.identity || *seq > changes.through);
    if reconcile {
        paths.extend(discover(root)?);
        // Include absent cached paths so out-of-band deletes are reconciled too.
        paths.extend(named("files")?);
    }
    // Those outside go last: an interrupted refresh leaves them, so the next
    // one reconciles again.
    let (outside, inside): (Vec<_>, Vec<_>) = paths.into_iter().partition(is_outside);
    let mut report = Refresh {
        reconciled: reconcile,
        ..Refresh::default()
    };
    for path in inside.into_iter().chain(outside) {
        #[cfg(test)]
        tests::before_file();
        anyhow::ensure!(!cancellation.is_cancelled(), "sessions indexing cancelled");
        refresh_file(connection, root, &path, locate, cancellation, &mut report)?;
    }
    let transaction = begin(connection)?;
    // Another process's refresh may run beside this one, so one that read the
    // journal earlier must not move the cursor back past what a faster one
    // covered.
    let stored = transaction
        .query_row("select identity,seq from cursor", [], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .optional()?;
    if !stored.is_some_and(|(identity, seq)| identity == changes.identity && seq >= changes.through)
    {
        transaction.execute("delete from cursor", [])?;
        transaction.execute(
            "insert into cursor values(?1,?2)",
            params![changes.identity, changes.through],
        )?;
    }
    // Added to an index an earlier Rho built too, without a new schema
    // version, which would rebuild it.
    transaction.execute_batch(
        "create index if not exists files_id on files(id,key);
         create index if not exists files_omitted on files(omitted) where omitted>0;",
    )?;
    transaction.commit()?;
    report.omitted_records = connection.query_row(OMITTED_SQL, [], |row| row.get(0))?;
    if let Err(error) = vacuum_if_bloated(connection, VACUUM_MIN_FREE_BYTES) {
        // Compaction is an optimization; the committed index is still valid.
        tracing::warn!(%error, "could not vacuum the sessions search index");
    }
    Ok(report)
}

/// How many refreshes in a row may fail to read a transcript before the
/// index stops counting it as missing ([`complete`]). A transcript that
/// changed while it was read, as a session saving a step does, reads on the
/// next try; a read that fails three times running is taken as lasting, such
/// as a file no one may read, which must not leave every search saying it
/// may miss matches. Such a transcript is still tried on every refresh.
pub(crate) const MAX_COUNTED_ATTEMPTS: u32 = 3;

/// Whether a refresh has read every transcript once: false before the first
/// finishes, as after a schema change. Until then searches leave reading
/// to the background build.
pub(crate) fn bootstrapped(connection: &Connection) -> rusqlite::Result<bool> {
    connection.query_row("select exists(select 1 from cursor)", [], |row| row.get(0))
}

/// Whether the index holds every transcript it can: [`bootstrapped`], with
/// no transcript waiting to be read again (`pending`) that has failed fewer
/// than [`MAX_COUNTED_ATTEMPTS`] times. Until then a search may miss
/// sessions.
pub(crate) fn complete(connection: &Connection) -> rusqlite::Result<bool> {
    connection.query_row(
        "select exists(select 1 from cursor)
             and not exists(select 1 from pending where attempts<?1)",
        [MAX_COUNTED_ATTEMPTS],
        |row| row.get(0),
    )
}

/// The lock this process's refresh of the index of `root`, a
/// [`RootSpelling::stored_root`], holds to its end. Searches at once refresh
/// the same files: in turn, the first reads them and the rest find them
/// indexed. Were it let go between files, each newcomer could take it from
/// the refresh under way, which might then never move the cursor.
fn turns_of(root: &Path) -> Arc<Mutex<()>> {
    static TURNS: Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());
    let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(turns.entry(root.to_path_buf()).or_default())
}

/// Waits up to `patience` for one of the [`turns_of`] an index, then fails as
/// SQLite does on a lock it cannot get ([`is_lock_contention`]).
///
/// [`is_lock_contention`]: crate::sqlite_support::is_lock_contention
fn take_turn<'t>(
    turns: &'t Mutex<()>,
    patience: Duration,
    cancellation: &CancellationToken,
) -> anyhow::Result<MutexGuard<'t, ()>> {
    const POLL: Duration = Duration::from_millis(10);
    let waiting = Instant::now();
    loop {
        anyhow::ensure!(!cancellation.is_cancelled(), "sessions indexing cancelled");
        match turns.try_lock() {
            Ok(turn) => return Ok(turn),
            Err(TryLockError::Poisoned(turn)) => return Ok(turn.into_inner()),
            Err(TryLockError::WouldBlock) => {}
        }
        let left = patience.saturating_sub(waiting.elapsed());
        if left.is_zero() {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                Some("another search is still refreshing the index".into()),
            )
            .into());
        }
        std::thread::sleep(POLL.min(left));
    }
}

/// Starts a write, waiting for another refresh's.
fn begin(connection: &mut Connection) -> rusqlite::Result<Transaction<'_>> {
    connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
}

/// Brings one transcript's evidence up to date, or drops it when the file is
/// gone or outside `root`. One whose read failed is left out, and one that
/// changed while it was read keeps the evidence it had; both are read again
/// next refresh (`pending`). A path that is no session transcript is left
/// out for good.
///
/// Another process may index the file, or it may change, until the write
/// lock is held, so what was read before is checked against the disk under it.
fn refresh_file(
    connection: &mut Connection,
    root: &Path,
    path: &Path,
    locate: Locate,
    cancellation: &CancellationToken,
    report: &mut Refresh,
) -> anyhow::Result<()> {
    let path_string = path.to_string_lossy();
    report.files_checked += 1;
    // One under another name of the root, as an older Rho wrote it, would list
    // its session twice.
    let listed = path.starts_with(root);
    let mut scope = None;
    let mut read = Err(ChangedWhileRead.into());
    if listed && path.try_exists()? {
        let indexed = IndexedFile::find(connection, &path_string)?;
        let stamp = Stamp::read(path);
        match (&stamp, &indexed) {
            // Git metadata can change independently of the transcript. Refresh
            // scope from the cached cwd without rebuilding evidence or anchors.
            (Ok(stamp), Some(indexed)) if *stamp == indexed.stamp => {
                scope = Some(resolve_scope(&indexed.cwd, Some(indexed)));
            }
            _ => {
                read = stamp
                    .and_then(|stamp| Reading::of(root, path, stamp, indexed.as_ref(), locate));
            }
        }
    }
    // A cancel during a long read writes nothing of that file; the files
    // committed before it stay.
    anyhow::ensure!(!cancellation.is_cancelled(), "sessions indexing cancelled");

    let transaction = begin(connection)?;
    let clear_pending = || transaction.execute("delete from pending where path=?1", [&path_string]);
    // Not counted as missing: its messages are read.
    let await_scope = || {
        transaction.execute(
            "insert or replace into pending(path,attempts) values(?1,?2)",
            params![path_string, MAX_COUNTED_ATTEMPTS],
        )
    };
    if !listed || !path.try_exists()? {
        clear_pending()?;
        transaction.execute("delete from files where path=?1", [&path_string])?;
        transaction.commit()?;
        return Ok(());
    }
    let on_disk = Stamp::read(path).ok();
    let stored = IndexedFile::find(&transaction, &path_string)?.map(|indexed| indexed.stamp);
    match read {
        Ok(read) if Some(&read.stamp) == on_disk.as_ref() => {
            clear_pending()?;
            read.write(&transaction, &path_string)?;
            if !read.scope.answered {
                await_scope()?;
            }
            report.files_updated += 1;
            report.bytes_read += read.stamp.size;
        }
        _ if stored.is_some() && stored == on_disk => match scope {
            Some(Scope {
                workspace,
                answered,
            }) => {
                clear_pending()?;
                let (worktree, repo) = (&workspace.worktree, &workspace.repo);
                transaction.execute(
                    "update files set worktree=?1,repo=?2
                     where path=?3 and (worktree,repo)<>(?1,?2)",
                    params![
                        worktree.to_string_lossy(),
                        repo.to_string_lossy(),
                        path_string
                    ],
                )?;
                if !answered {
                    await_scope()?;
                }
            }
            // Another process read it, and may have left its scope to resolve.
            None => {
                transaction.execute(
                    "delete from pending where path=?1 and attempts<>?2",
                    params![path_string, MAX_COUNTED_ATTEMPTS],
                )?;
            }
        },
        read => {
            let error = read.err().unwrap_or_else(|| ChangedWhileRead.into());
            if !error.is::<ChangedWhileRead>() {
                transaction.execute("delete from files where path=?1", [&path_string])?;
            }
            if transient(&error) {
                // One already indexed may have waited for its scope alone.
                transaction.execute(
                    "insert into pending(path,attempts) values(?1,1)
                     on conflict(path) do update set attempts=iif(?2,1,attempts+1)",
                    params![path_string, stored.is_some()],
                )?;
            } else {
                clear_pending()?;
                tracing::debug!(%error, path = %path.display(), "not a session transcript; not indexed");
            }
            report.skipped_files += 1;
        }
    }
    transaction.commit()?;
    Ok(())
}

/// Measured on a 331 MiB cache with 165 MiB free: `VACUUM` took ~0.5 s and
/// halved the file. 50 MiB keeps rewrites rare relative to that cost.
const VACUUM_MIN_FREE_BYTES: u64 = 50 * 1024 * 1024;

/// Page accounting for the search cache file.
#[derive(Debug)]
struct Pages {
    size: u64,
    total: u64,
    free: u64,
}

impl Pages {
    fn read(connection: &Connection) -> rusqlite::Result<Self> {
        let pragma = |name| connection.pragma_query_value(None, name, |row| row.get(0));
        Ok(Self {
            size: pragma("page_size")?,
            total: pragma("page_count")?,
            free: pragma("freelist_count")?,
        })
    }

    /// SQLite keeps pages freed by session deletes on its freelist instead of
    /// returning them to the OS. Requiring a quarter of the file to be free
    /// keeps a large, mostly live cache from being rewritten for a sliver.
    fn worth_vacuuming(&self, min_free_bytes: u64) -> bool {
        self.free * self.size >= min_free_bytes && self.free * 4 >= self.total
    }
}

/// Run `VACUUM` once enough of the cache is free, then truncate the WAL so the
/// rewritten pages do not linger beside the shrunken database.
///
/// A concurrent reader can block the truncate. The vacuum is not retried
/// because the freelist is already empty; SQLite finishes shrinking the file
/// when the last connection closes, and search opens one connection per call.
fn vacuum_if_bloated(connection: &Connection, min_free_bytes: u64) -> rusqlite::Result<()> {
    let pages = Pages::read(connection)?;
    if !pages.worth_vacuuming(min_free_bytes) {
        return Ok(());
    }
    connection.execute_batch("vacuum")?;
    let checkpoint_blocked: bool =
        connection.query_row("pragma wal_checkpoint(truncate)", [], |row| row.get(0))?;
    tracing::debug!(
        ?pages,
        checkpoint_blocked,
        "vacuumed the sessions search index"
    );
    Ok(())
}

fn discover(root: &Path) -> anyhow::Result<BTreeSet<PathBuf>> {
    let mut paths = BTreeSet::new();
    for workspace in fs::read_dir(root)? {
        let workspace = workspace?;
        if !workspace.file_type()?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(workspace.path())? {
            let entry = entry?;
            if entry.file_type()?.is_symlink() {
                continue;
            }
            let Some(unit) = SessionUnit::from_path(&entry.path()) else {
                continue;
            };
            paths.insert(unit.transcript_path());
        }
    }
    Ok(paths)
}

/// What the index keeps of a transcript, read before the write lock is taken.
struct Reading {
    id: String,
    stamp: Stamp,
    cwd: PathBuf,
    scope: Scope,
    person_facing: bool,
    bot: Option<(BotRoot, BotPlace)>,
    omitted: usize,
    /// In transcript order.
    evidence: Vec<Evidence>,
}

impl Reading {
    /// Reads the transcript at `path`, as a load of it shows it: the display
    /// rows along its active branch, each with where `locate` says replay
    /// shows it. One that does not load has no evidence and is reported
    /// omitted, as it does not open: its stamp is kept, so it is not read
    /// again until it changes. A read that fails is an error, which the
    /// caller retries.
    fn of(
        root: &Path,
        path: &Path,
        stamp: Stamp,
        indexed: Option<&IndexedFile>,
        locate: Locate,
    ) -> anyhow::Result<Self> {
        // Reject symlinks in the whole session-relative path, including
        // journal entries written by a different process.
        let relative = path.strip_prefix(root)?;
        let mut checked = root.to_path_buf();
        for component in relative.components() {
            anyhow::ensure!(
                matches!(component, std::path::Component::Normal(_)),
                "invalid session path"
            );
            checked.push(component);
            anyhow::ensure!(
                !fs::symlink_metadata(&checked)?.file_type().is_symlink(),
                "symlinked session path"
            );
        }
        let id = SessionUnit::from_path(path)
            .and_then(|unit| unit.id())
            .ok_or_else(|| anyhow::anyhow!("invalid session unit"))?;
        let transcript = match Transcript::load(root, path, &id, &stamp) {
            Ok(transcript) => transcript,
            Err(error) if transient(&error) => return Err(error),
            Err(error) => {
                tracing::debug!(%error, path = %path.display(), "session does not load; not indexed");
                Transcript::unloadable()
            }
        };
        let scope = if transcript.cwd.as_os_str().is_empty() {
            Scope {
                workspace: Workspace {
                    worktree: PathBuf::new(),
                    repo: PathBuf::new(),
                },
                answered: true,
            }
        } else {
            resolve_scope(&transcript.cwd, indexed)
        };
        let locations = locate(&transcript.rows);
        let evidence = search_evidence::extract(&transcript.rows, locations);
        Ok(Self {
            id,
            stamp,
            cwd: transcript.cwd,
            scope,
            person_facing: transcript.person_facing,
            bot: transcript.bot,
            omitted: transcript.omitted,
            evidence,
        })
    }

    /// Makes this what the index holds of the transcript at `path`.
    fn write(&self, transaction: &Transaction<'_>, path: &str) -> rusqlite::Result<()> {
        let key = hex::encode(Sha256::digest(path.as_bytes()));
        // Not `insert or replace`, whose delete cascades to the evidence.
        transaction.execute(
            "insert into files(key,path,id,cwd,worktree,repo,size,stamp,omitted,person_facing,bot) values(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
             on conflict(key) do update set
                 id=excluded.id, cwd=excluded.cwd, worktree=excluded.worktree,
                 repo=excluded.repo, size=excluded.size, stamp=excluded.stamp,
                 omitted=excluded.omitted, person_facing=excluded.person_facing,
                 bot=excluded.bot",
            params![key, path, self.id, self.cwd.to_string_lossy(), self.scope.workspace.worktree.to_string_lossy(), self.scope.workspace.repo.to_string_lossy(), self.stamp.size, self.stamp.modified, self.omitted, self.person_facing, self.bot.map(in_index)],
        )?;
        search_evidence::write(transaction, &key, &self.evidence)
    }
}

/// A transcript as the index reads it.
struct Transcript {
    /// The workspace its header names; empty for one that does not load.
    cwd: PathBuf,
    person_facing: bool,
    /// The place of the machine's bot whose folder it works in, whether the
    /// bot is on or off: a search asks that.
    bot: Option<(BotRoot, BotPlace)>,
    /// Its display rows along the active branch.
    rows: Vec<ProjectedMessage>,
    /// Records left out: a last one still being written, or the whole
    /// transcript when it does not load.
    omitted: usize,
}

/// `place` as the index names it.
fn in_index((root, place): (BotRoot, BotPlace)) -> String {
    match place {
        BotPlace::Chat => "chat".to_owned(),
        BotPlace::Channel(_) => super::search_scope::channel_key(root),
    }
}

impl Transcript {
    /// Reads session `id`'s transcript at `path`, `stamp.size` bytes long,
    /// in session root `root`. Fails for a transcript that does not load,
    /// or a read that failed ([`transient`]).
    fn load(root: &Path, path: &Path, id: &str, stamp: &Stamp) -> anyhow::Result<Self> {
        let mut reader = BufReader::new(File::open(path)?);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let header: serde_json::Value = serde_json::from_str(&line)?;
        anyhow::ensure!(header["type"] == "session", "missing session header");
        let version = header["version"].as_u64().unwrap_or(0);
        anyhow::ensure!(
            super::persistence::SUPPORTED_SESSION_VERSIONS.contains(&version),
            "unsupported session format {version}"
        );
        anyhow::ensure!(
            header["id"].as_str() == Some(id),
            "session identity mismatch"
        );
        let cwd = PathBuf::from(
            header["cwd"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("missing session workspace"))?,
        );
        anyhow::ensure!(
            path.starts_with(layout::session_dir_in_root(root, &cwd)),
            "session workspace mismatch"
        );
        // A header without an origin predates them, so its evidence stays in
        // person-facing scopes, like an unreadable one's.
        let bot = root
            .parent()
            .and_then(|rho_home| crate::paths::bot_address(&cwd, rho_home));
        let person_facing = serde_json::from_value::<SessionOrigin>(header["origin"].clone())
            .ok()
            .is_none_or(SessionOrigin::is_person_facing);
        let rows = active_display_from_tree(&SessionTree::load(path)?)?;
        // A load skips a last record still being written, which the index
        // reports as omitted until it ends.
        let torn = torn_tail(&mut reader.into_inner(), stamp.size)?;
        Ok(Self {
            cwd,
            person_facing,
            bot,
            rows,
            omitted: usize::from(torn),
        })
    }

    /// One that does not load: no evidence, the whole of it omitted.
    fn unloadable() -> Self {
        Self {
            cwd: PathBuf::new(),
            person_facing: false,
            bot: None,
            rows: Vec::new(),
            omitted: 1,
        }
    }
}

/// A transcript that changed while the index read it, which the next
/// refresh reads again.
#[derive(Debug, thiserror::Error)]
#[error("session changed during indexing; retry")]
struct ChangedWhileRead;

/// Whether indexing failed in a way a later refresh may not: a read that
/// failed, as on a full or unmounted disk, or a transcript that changed
/// while it was read. Text that is not UTF-8 reads as a failed read but is
/// a malformed transcript.
fn transient(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.is::<ChangedWhileRead>()
            || cause
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() != std::io::ErrorKind::InvalidData)
    })
}

/// Whether the last record of the transcript `file`, `size` bytes long, is
/// torn: unterminated and cut short, as a write still under way leaves it,
/// which a load skips (`SessionTree::load`).
fn torn_tail(file: &mut File, size: u64) -> std::io::Result<bool> {
    const CHUNK: u64 = 64 * 1024;
    // Find where the last record starts, then read it once.
    let mut start = 0;
    let mut end = size;
    let mut chunk = Vec::new();
    while end > 0 {
        let from = end.saturating_sub(CHUNK);
        chunk.resize((end - from) as usize, 0);
        file.seek(SeekFrom::Start(from))?;
        file.read_exact(&mut chunk)?;
        if let Some(newline) = chunk.iter().rposition(|&byte| byte == b'\n') {
            start = from + newline as u64 + 1;
            break;
        }
        end = from;
    }
    let mut tail = vec![0; (size - start) as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut tail)?;
    Ok(!tail.trim_ascii().is_empty()
        && serde_json::from_slice::<serde::de::IgnoredAny>(&tail)
            .is_err_and(|error| error.is_eof()))
}
