//! Brings the search index up to date on a thread of its own, for which a
//! search waits only so long. With many sessions at work one refresh can take
//! minutes. It goes on to its end, so the next one starts from what it read.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError},
    time::{Duration, Instant},
};

use rho_sdk::CancellationToken;
use rusqlite::{Connection, ErrorCode};

use super::search_index::{self, older, Locate, Refresh};
use crate::sqlite_support::is_lock_contention;

/// How long a search waits before it answers from what the index holds.
#[cfg(not(test))]
pub const PATIENCE: Duration = Duration::from_secs(3);
/// Tests expect what they just saved, however busy the machine is.
#[cfg(test)]
pub(crate) const PATIENCE: Duration = Duration::from_secs(60);
/// The same for one that asks for a reconcile, which looks at every file.
const RECONCILE_PATIENCE: Duration = Duration::from_secs(60);

/// The longest the queries of one search may take together. One can read a row
/// for each message that holds a common word, for minutes on a large index.
pub(super) const LONGEST: Duration = Duration::from_secs(10 * 60);

/// The search index of session root `root` with every change up to this call,
/// within [`PATIENCE`], or [`RECONCILE_PATIENCE`] with `reconcile`. When it
/// takes longer or fails, the index as it is, with `may_miss_recent`.
/// Its queries end with `cancellation` or after [`LONGEST`] ([`why_ended`]).
pub fn up_to_date(
    root: &Path,
    reconcile: bool,
    locate: Locate,
    cancellation: &CancellationToken,
) -> anyhow::Result<(Connection, Refresh)> {
    let patience = if reconcile {
        RECONCILE_PATIENCE
    } else {
        PATIENCE
    };
    up_to_date_within(patience, root, reconcile, locate, cancellation)
}

/// [`up_to_date`], which waits up to `patience` in any case.
pub fn up_to_date_within(
    patience: Duration,
    root: &Path,
    reconcile: bool,
    locate: Locate,
    cancellation: &CancellationToken,
) -> anyhow::Result<(Connection, Refresh)> {
    /// How often the wait looks for the end of the refresh, or a cancel.
    const POLL: Duration = Duration::from_millis(10);
    let asked = Instant::now();
    // Before the refresh, which may hold the lock that a first open needs.
    let mut connection = search_index::open(root)?;
    let of = root.to_owned();
    let waiting = CancellationToken::new();
    let waits = waiting.clone();
    let refreshing = std::thread::Builder::new()
        .name("session-search-refresh".into())
        .spawn(move || {
            search_index::open(&of)
                .and_then(|mut connection| {
                    search_index::refresh(&mut connection, &of, reconcile, locate, &waits)
                })
                .inspect_err(|error| {
                    if !is_lock_contention(error.as_ref()) {
                        tracing::warn!(target: "rho_coding_agent::session::search_refresh", %error, "could not refresh the sessions search index");
                    }
                })
                .ok()
        })?;
    while !refreshing.is_finished() && asked.elapsed() < patience && !cancellation.is_cancelled() {
        std::thread::sleep(POLL);
    }
    // One still waiting for its turn leaves. One under way goes on, as others
    // wait for it too.
    waiting.cancel();
    anyhow::ensure!(!cancellation.is_cancelled(), "sessions lookup cancelled");
    let refreshed = if refreshing.is_finished() {
        refreshing.join().ok().flatten()
    } else {
        None
    };
    let mut refresh = refreshed.unwrap_or(Refresh {
        may_miss_recent: true,
        ..Refresh::default()
    });
    refresh.indexing = !search_index::complete(&connection)?;
    if !search_index::is_built(&connection)? {
        if let Err(error) = older::attach(&connection, root) {
            tracing::warn!(target: "rho_coding_agent::session::search_refresh", %error, "could not search the index of an older rho");
        }
    }
    end_queries(&mut connection, LONGEST, cancellation)?;
    Ok((connection, refresh))
}

/// When the last refreshes of an index that got to their end began. One covers
/// all who asked before that, so any number of searches wait for two at most.
#[derive(Debug, Default)]
pub(super) struct LastBegan {
    any: Option<Instant>,
    reconcile: Option<Instant>,
}

impl LastBegan {
    /// Whether one covers a search that `asked` then. Only a reconcile covers
    /// one that asks for that, as it looks at more.
    pub(super) fn covers(&self, asked: Instant, reconcile: bool) -> bool {
        let last = if reconcile { self.reconcile } else { self.any };
        last.is_some_and(|last| last > asked)
    }

    pub(super) fn ended(&mut self, began: Instant, reconcile: bool) {
        self.any = Some(began);
        if reconcile {
            self.reconcile = Some(began);
        }
    }
}

pub(super) type Turns = Mutex<LastBegan>;

/// The lock this process's refresh of the index of `root`, a
/// `RootSpelling::stored_root`, holds to its end. Searches at once refresh
/// the same files: in turn, the first reads them and the rest find them
/// indexed. Were it let go between files, each newcomer could take it from
/// the refresh under way, which might then never move the cursor.
pub(super) fn turns_of(root: &Path) -> Arc<Turns> {
    static TURNS: Mutex<BTreeMap<PathBuf, Arc<Turns>>> = Mutex::new(BTreeMap::new());
    let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(turns.entry(root.to_path_buf()).or_default())
}

/// Waits up to `patience`, or until `cancellation`, for one of the [`turns_of`]
/// an index, then fails as SQLite does on a lock it cannot get
/// ([`is_lock_contention`]).
pub(super) fn take_turn<'t>(
    turns: &'t Turns,
    patience: Duration,
    cancellation: &CancellationToken,
) -> anyhow::Result<MutexGuard<'t, LastBegan>> {
    const POLL: Duration = Duration::from_millis(10);
    let waiting = Instant::now();
    loop {
        match turns.try_lock() {
            Ok(turn) => return Ok(turn),
            Err(TryLockError::Poisoned(turn)) => return Ok(turn.into_inner()),
            Err(TryLockError::WouldBlock) => {}
        }
        let left = patience.saturating_sub(waiting.elapsed());
        if left.is_zero() || cancellation.is_cancelled() {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                Some("another search is still refreshing the index".into()),
            )
            .into());
        }
        std::thread::sleep(POLL.min(left));
    }
}

/// How long a refresh waits for the one under way: as long as its search does,
/// but not at all for the first build, which takes far longer, so searches
/// meanwhile answer at once.
pub(super) fn turn_patience(
    connection: &Connection,
    reconcile: bool,
) -> rusqlite::Result<Duration> {
    Ok(if reconcile || search_index::is_built(connection)? {
        Duration::MAX
    } else {
        Duration::ZERO
    })
}

pub(super) fn end_queries(
    connection: &mut Connection,
    longest: Duration,
    cancellation: &CancellationToken,
) -> rusqlite::Result<()> {
    /// Steps of SQLite's machine between two looks, some for each row.
    const STEPS: i32 = 1_000;
    let (started, cancelled) = (Instant::now(), cancellation.clone());
    let is_over = move || cancelled.is_cancelled() || started.elapsed() >= longest;
    connection.progress_handler(STEPS, Some(is_over))
}

/// `error` of a query on the connection of [`up_to_date`], or why it was ended.
pub fn why_ended(error: anyhow::Error) -> anyhow::Error {
    let code = error
        .downcast_ref()
        .and_then(rusqlite::Error::sqlite_error_code);
    if code != Some(ErrorCode::OperationInterrupted) {
        return error;
    }
    anyhow::anyhow!(
        "sessions lookup was cancelled or took over {} minutes; try rarer words or a narrower scope",
        LONGEST.as_secs() / 60
    )
}

#[cfg(test)]
#[path = "search_refresh_tests.rs"]
mod tests;
