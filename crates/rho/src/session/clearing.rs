//! What deleted sessions leave in Rho's databases, and clearing it.
//!
//! The table `to_clear` in the session index is the one place that says what
//! is still to clear. A delete names the session there before its files go
//! ([`record_delete`]), so one cut short is finished later. A trigger names
//! the transcript of any other row that leaves the index: one an older Rho
//! deleted, or one whose files are merely away. The daemon alone clears them:
//! first the text, then single words, and then the entry goes. The one row of
//! `clearing` holds when words were last cleared, and whether the databases
//! were rewritten without what deletes left before all this.
//!
//! Every connection overwrites what it deletes (`secure_delete`). That leaves
//! the copies in each write-ahead log, which goes once emptied, and the words
//! in the full-text index, which keeps a deleted row's until its segments are
//! merged.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use rho_sdk::CancellationToken;
use rusqlite::{params, Connection, Transaction};

use super::{
    delete, index, layout::SessionUnit, lease, persistence::ResolvedSession, search_index,
    search_merge,
};
use crate::{
    git::is_missing, paths::drafts_database_path, sqlite_support, subagent::unix_now_secs,
};

/// Makes the tables, and the trigger that names every row that leaves the
/// index. An entry whose text is cleared no longer needs its id: a row that
/// leaves after that is of a session that was back.
///
/// Earlier deletes left nothing in an index that `is_new`. It may stand in for
/// one that is away with all its sessions, whose jobs must keep their text.
pub(super) fn install(transaction: &Transaction<'_>, is_new: bool) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "create table if not exists to_clear (
             path text primary key, id text, cwd text,
             text_cleared integer not null default 0,
             named_at integer not null default (cast(strftime('%s','now') as integer)));
         create table if not exists clearing (
             words_cleared_at integer, is_rewritten integer not null);
         create trigger if not exists to_clear_session_delete after delete on sessions begin
             insert into to_clear(path) values(old.path)
                 on conflict(path) do update set
                     id=case when text_cleared then null else id end,
                     cwd=case when text_cleared then null else cwd end,
                     text_cleared=0, named_at=excluded.named_at;
         end;",
    )?;
    transaction.execute(
        "insert into clearing(is_rewritten) select ?1 where not exists (select 1 from clearing)",
        [is_new],
    )?;
    Ok(())
}

/// A session whose transcript was at `path` and left the index.
#[derive(Debug)]
pub(crate) struct Gone {
    path: PathBuf,
    deleted: Option<Deleted>,
}

/// One a person or Rho deleted, rather than one whose files may come back.
#[derive(Debug)]
struct Deleted {
    id: String,
    cwd: PathBuf,
}

impl Gone {
    /// The session's id, if it was deleted: all that is kept of it goes. One
    /// that isn't there may be a moved folder or a home not mounted.
    pub(crate) fn deleted(&self) -> Option<&str> {
        self.deleted.as_ref().map(|deleted| deleted.id.as_str())
    }

    /// Whether its transcript is gone, for sure.
    pub(crate) fn is_gone(&self) -> bool {
        fs::symlink_metadata(&self.path).is_err_and(|error| is_missing(&error))
    }
}

/// What is still to clear.
#[derive(Debug, Default)]
pub(crate) struct Pending {
    /// Those whose text is still to clear.
    pub(crate) gone: Vec<Gone>,
    /// Whether to clear the words of the others now (see [`words_are_due`]).
    pub(crate) words_are_due: bool,
    /// Whether what deletes left before Rho overwrote it is still there.
    pub(crate) leftovers: bool,
}

/// How long nothing was deleted before the words are cleared, so sessions
/// deleted one after the other share one merge.
const QUIET: Duration = Duration::from_secs(10 * 60);

/// How long words wait at the most, and how far apart merges are otherwise. A
/// merge rewrites the word index, for 1 delete as for 20: it wrote 4.5 GB on
/// an index of 4.1 GB.
const MERGE_PERIOD: Duration = Duration::from_secs(24 * 60 * 60);

/// Whether to clear the words of sessions `named_at` those times, when words
/// were last cleared at `last`.
fn words_are_due(now: u64, named_at: &[u64], last: Option<u64>) -> bool {
    // A time ahead of the clock, which was set back, counts as long ago.
    let is_past = |at: u64, period: Duration| now.abs_diff(at) >= period.as_secs();
    let is_quiet = named_at.iter().all(|at| is_past(*at, QUIET));
    let may_merge = last.is_none_or(|at| is_past(at, MERGE_PERIOD));
    !named_at.is_empty()
        && (is_quiet && may_merge || named_at.iter().any(|at| is_past(*at, MERGE_PERIOD)))
}

/// Names `session` as deleted. Call under its delete lease, before its files
/// go.
pub(super) fn record_delete(root: &Path, session: &ResolvedSession) -> anyhow::Result<()> {
    let path = index::RootSpelling::of(root).to_stored(&session.path);
    let db = index::open_index(root)?;
    let connection = db.lock().expect("session index connection poisoned");
    connection.execute(
        "insert into to_clear(path,id,cwd) values(?1,?2,?3)
         on conflict(path) do update set id=excluded.id, cwd=excluded.cwd, text_cleared=0,
             named_at=excluded.named_at",
        params![
            path.to_string_lossy(),
            session.id,
            session.cwd.to_string_lossy()
        ],
    )?;
    // A power loss must not take it back once the files are gone.
    index::sync_committed_writes(connection)
}

/// What is to clear in session root `root`. Without an index, as in a new home
/// or one where nothing is saved, nothing is, and none is made.
pub(crate) fn pending(root: &Path) -> anyhow::Result<Pending> {
    if !index::database_path(root).try_exists()? {
        return Ok(Pending::default());
    }
    with_index(root, |connection| {
        let gone = connection
            .prepare("select path,id,cwd from to_clear where not text_cleared")?
            .query_map([], |row| {
                let id: Option<String> = row.get(1)?;
                let cwd: Option<String> = row.get(2)?;
                Ok(Gone {
                    path: PathBuf::from(row.get::<_, String>(0)?),
                    deleted: id.zip(cwd).map(|(id, cwd)| Deleted {
                        id,
                        cwd: PathBuf::from(cwd),
                    }),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let waiting: Vec<u64> = connection
            .prepare("select named_at from to_clear where text_cleared")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let (last, is_rewritten): (_, bool) = connection.query_row(
            "select words_cleared_at,is_rewritten from clearing",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(Pending {
            gone,
            words_are_due: words_are_due(unix_now_secs(), &waiting, last),
            leftovers: !is_rewritten,
        })
    })
}

/// Clears the text of `gone` from the session list and the search index, all
/// but its words in the full-text index; whether it did. Not while something
/// deletes or opens the session, nor once its transcript is back: its entry
/// then goes.
pub(crate) fn clear_text(root: &Path, gone: &Gone) -> anyhow::Result<bool> {
    let _lease = match &gone.deleted {
        Some(deleted) => match lease::lock_existing(root, &deleted.cwd, &deleted.id) {
            Ok(lock) => Some(lock),
            // The folder it is in went too, so nothing holds it.
            Err(error) if is_missing(&error) => None,
            Err(_) => return Ok(false),
        },
        None => None,
    };
    let path = gone.path.to_string_lossy();
    if !gone.is_gone() {
        if gone.path.try_exists()? {
            with_index(root, |connection| {
                Ok(connection.execute("delete from to_clear where path=?1", [&path])?)
            })?;
        }
        return Ok(false);
    }
    if let Some(id) = gone.deleted() {
        // A delete cut short left its row, and may have left the rest of its
        // folder. Only now: once the text is cleared, a folder there may be
        // one being restored.
        if let Some(unit) = SessionUnit::from_path(&gone.path) {
            unit.delete_from_disk()?;
        }
        with_index(root, |connection| {
            Ok(connection.execute(
                "delete from sessions where id=?1 and path=?2",
                params![id, path],
            )?)
        })?;
    }
    match search_index::open_existing(root)? {
        Some(mut search) => Ok(search_index::forget(&mut search, &path, || gone.is_gone())?),
        None => Ok(true),
    }
}

/// Clears what was left unsent in session `id`, of which no copy is saved.
pub(crate) fn clear_drafts(root: &Path, id: &str) -> anyhow::Result<()> {
    Ok(delete::remove_drafts(root, std::iter::once(id))?)
}

/// Records that the text of `gone` is cleared, in the job records too.
pub(crate) fn text_is_cleared(root: &Path, gone: &Gone) -> anyhow::Result<()> {
    sync_logs(root)?;
    with_index(root, |connection| {
        connection.execute(
            "update to_clear set text_cleared=1 where path=?1",
            [gone.path.to_string_lossy()],
        )?;
        Ok(())
    })
}

/// Has the words of all that is still to clear count as due (see
/// [`words_are_due`]).
pub(crate) fn words_are_wanted(root: &Path) -> anyhow::Result<()> {
    with_index(root, |connection| {
        connection.execute("update to_clear set named_at=0", [])?;
        Ok(())
    })
}

/// Clears the words of sessions whose text is cleared from the full-text
/// index, in small steps, between which others write. Goes on with a merge
/// that a stop cut short. At once: a caller that can wait asks
/// [`Pending::words_are_due`]. Then call [`empty_logs`].
pub(crate) fn clear_words(root: &Path, stopping: &CancellationToken) -> anyhow::Result<()> {
    clear_words_in_steps(root, search_merge::MERGE_PAGES, || {
        anyhow::ensure!(!stopping.is_cancelled(), "Rho is stopping");
        std::thread::sleep(MERGE_PAUSE);
        Ok(())
    })
}

/// [`clear_words`] in steps of `pages`; it stops when `between_steps` fails.
fn clear_words_in_steps(
    root: &Path,
    pages: i64,
    between_steps: impl FnMut() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let search = search_index::open_existing(root)?;
    let goes_on = match &search {
        Some(search) => search_merge::merge_is_begun(search)?,
        None => false,
    };
    if !goes_on {
        // Not those whose text is cleared while the merge runs, before or
        // after a restart. An older Rho takes any number but 0 for cleared.
        with_index(root, |connection| {
            Ok(connection.execute("update to_clear set text_cleared=2 where text_cleared", [])?)
        })?;
    }
    if let Some(search) = &search {
        search_merge::merge_words(search, pages, between_steps)?;
    }
    sync_logs(root)?;
    with_index(root, |connection| {
        let transaction = connection.transaction()?;
        transaction.execute("delete from to_clear where text_cleared=2", [])?;
        transaction.execute("update clearing set words_cleared_at=?1", [unix_now_secs()])?;
        Ok(transaction.commit()?)
    })?;
    // Last, or a stop in between would have it all merged again.
    if let Some(search) = &search {
        search_merge::end_merge(search)?;
    }
    Ok(())
}

/// How long the merge lets others write after each step: the longest SQLite
/// sleeps between two tries for the lock.
const MERGE_PAUSE: Duration = Duration::from_millis(100);

/// Clears all words, then rewrites the databases without what deletes left in
/// them before Rho overwrote it. Each step is recorded, so the next call after
/// a stop goes on from there. Then call [`leftovers_are_cleared`].
///
/// # Errors
///
/// When the disk lacks the space, before anything is written.
pub(crate) fn clear_leftovers(root: &Path, stopping: &CancellationToken) -> anyhow::Result<()> {
    clear_leftovers_with(root, stopping, |database| {
        Ok(sqlite_support::vacuum(database, stopping)?)
    })
}

/// [`clear_leftovers`], which has `rewrite` rewrite each database.
fn clear_leftovers_with(
    root: &Path,
    stopping: &CancellationToken,
    mut rewrite: impl FnMut(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let (words_are_cleared, rewritten) = with_index(root, |connection| {
        // Only while it is needed: a part of the schema would have every
        // process migrate the index as it opens it.
        connection.execute_batch("create table if not exists rewritten (path text primary key)")?;
        let rewritten: HashSet<String> = connection
            .prepare("select path from rewritten")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        // Set by any merge of all words, which leaves none of before it.
        let words_are_cleared: bool = connection.query_row(
            "select words_cleared_at is not null from clearing",
            [],
            |row| row.get(0),
        )?;
        Ok((words_are_cleared, rewritten))
    })?;
    let mut databases = databases(root);
    databases.retain(|database| !rewritten.contains(&*database.to_string_lossy()));
    for database in &databases {
        sqlite_support::check_room_to_vacuum(database)?;
    }
    // A stop between the record and the end of the merge left FTS5 merging
    // nothing by itself.
    let merge_is_open = match search_index::open_existing(root)? {
        Some(search) => search_merge::merge_is_begun(&search)?,
        None => false,
    };
    if !words_are_cleared || merge_is_open {
        clear_words(root, stopping)?;
    }
    for database in &databases {
        rewrite(database)?;
        sqlite_support::sync_log(database)?;
        with_index(root, |connection| {
            connection.execute(
                "insert or ignore into rewritten values(?1)",
                [database.to_string_lossy()],
            )?;
            Ok(())
        })?;
    }
    Ok(())
}

/// Records that nothing is left of what was deleted before Rho overwrote it.
pub(crate) fn leftovers_are_cleared(root: &Path) -> anyhow::Result<()> {
    sync_logs(root)?;
    with_index(root, |connection| {
        connection.execute_batch(
            "begin immediate;
             update clearing set is_rewritten=1;
             drop table if exists rewritten;
             commit;",
        )?;
        Ok(())
    })
}

/// Empties the logs, which may hold copies of what is cleared.
pub(crate) fn empty_logs(root: &Path) -> anyhow::Result<()> {
    for database in databases(root) {
        anyhow::ensure!(
            sqlite_support::empty_log(&database)?,
            "{} is being read; it is tried again",
            database.display()
        );
    }
    Ok(())
}

/// Makes what was cleared outlast a power loss, before the index says so:
/// each database has a log of its own, and a commit doesn't wait for the disk.
fn sync_logs(root: &Path) -> anyhow::Result<()> {
    for database in databases(root) {
        sqlite_support::sync_log(&database)?;
    }
    Ok(())
}

/// Runs `work` on the session index. It is shared, so no file work in it.
fn with_index<T>(
    root: &Path,
    work: impl FnOnce(&mut Connection) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let db = index::open_index(root)?;
    let mut connection = db.lock().expect("session index connection poisoned");
    work(&mut connection)
}

/// The databases that hold sessions' text, those that are there, the largest
/// last.
fn databases(root: &Path) -> Vec<PathBuf> {
    let drafts = root.parent().map(drafts_database_path);
    drafts
        .into_iter()
        .chain([
            index::database_path(root),
            search_index::database_path(root),
        ])
        .filter(|path| path.is_file())
        .collect()
}

#[cfg(test)]
#[path = "clearing_tests.rs"]
mod tests;
