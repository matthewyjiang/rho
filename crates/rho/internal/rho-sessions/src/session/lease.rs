//! Single-writer leases on session files.
//!
//! One Rho process writes a session file at a time. Opening a session takes
//! an exclusive lock (`flock` on Unix) on `.{id}.active.lock` in its
//! workspace's session directory, and deleting one takes the same lock. So
//! another process can neither open nor delete a session this one has open,
//! nor open one this one is deleting. The OS drops the lock when its holder
//! exits, so a crashed process leaves only an unlocked file, and nothing
//! reads the file's existence as a hold.
//!
//! A lock taken twice conflicts even within one process, because each open
//! file handle holds its own. So a process locks each session once and
//! counts its holders in [`HELD`]: another open of a session this process
//! already has open (an ACP `session/load` replacing its live session, the
//! TUI's `/resume` of its current session) shares that lock, and the last
//! holder to close releases it. Sharing the lock does not share the writer:
//! each open has its own append cursor, so a host retires the session it
//! replaces before the replacement writes.
//!
//! A host that cannot retire the other writers in its process holds its
//! session alone instead ([`SessionLease::hold_alone`]): the daemon running
//! a person's turns in a finished subagent's session, which a follow-up run
//! of that subagent in the same process would otherwise write beside. No
//! other open in this process shares a lock held alone, until it closes.
//!
//! Locks go through fs2 rather than `std::fs::File::try_lock`, which std
//! does not implement on Android.

use std::{
    collections::{btree_map::Entry, BTreeMap, BTreeSet},
    fmt,
    fs::{File, OpenOptions},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard},
};

use super::{index::RootSpelling, layout};
use crate::presentation::label::short_id;

/// The session locks this process holds, by lock file path.
static HELD: Mutex<BTreeMap<PathBuf, HeldLock>> = Mutex::new(BTreeMap::new());

/// One session lock this process holds.
struct HeldLock {
    publication: Arc<RwLock<()>>,
    file: File,
    hold: Hold,
}

/// The sessions open here whose last save wrote their index row too, by lock
/// file path. Each later save does again, so a row behind its file is one
/// whose write is about to follow. [`SessionLease`]'s drop takes a session
/// out before it unlocks it, so none is here that this process doesn't hold.
///
/// Apart from [`HELD`], which an open keeps while it waits for the disk:
/// every list and save takes this one. Take no other lock and touch no file
/// while holding it.
static FOLLOWED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// The sessions in [`FOLLOWED`] at one moment.
pub(super) struct FollowingRows(BTreeSet<PathBuf>);

impl FollowingRows {
    pub(super) fn now() -> Self {
        Self(
            FOLLOWED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        )
    }

    /// Whether they include session `id` of the workspace `workspace_key`
    /// names, under `stored_root`, a [`RootSpelling::stored_root`].
    pub(super) fn contains(&self, stored_root: &Path, workspace_key: &str, id: &str) -> bool {
        self.0
            .contains(&stored_root.join(workspace_key).join(lock_file_name(id)))
    }
}

/// What this process holds a session's lock for.
#[derive(Clone, Copy)]
enum Hold {
    /// Open, by `holders` [`SessionLease`]s.
    Open {
        holders: NonZeroUsize,
        sharing: Sharing,
    },
    /// Being deleted, by the one lease that never shares it.
    Delete,
}

/// Whether another open in this process may share an open session's lock.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sharing {
    /// Any open in this process shares it.
    Shared,
    /// Only clones of the lease that holds it alone share it.
    Alone,
}

/// What a session lease is taken for.
#[derive(Clone, Copy, Debug)]
pub(super) enum LeasePurpose {
    /// Opening the session, to read and write its file.
    Open,
    /// Deleting the session's files.
    Delete,
}

/// A held session lease. Cloning one shares the lock. Dropping the last one
/// of a session unlocks explicitly before closing the file: a child process
/// spawned elsewhere in Rho shares the open file description from fork until
/// its exec closes it (Rust opens every file close-on-exec), so closing the
/// handle alone could keep the session looking open.
#[derive(Debug)]
pub(crate) struct SessionLease {
    publication: Arc<RwLock<()>>,
    path: PathBuf,
    /// The session's id, for a refusal to name.
    id: String,
}

/// Refusal to open or delete a session something else holds. Two writers
/// would interleave the file's records, and a delete would pull the file
/// out from under an open.
#[derive(Debug)]
pub struct SessionInUse {
    id: String,
    by: InUseBy,
}

/// What holds a session a lease was refused for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InUseBy {
    /// Another Rho process has it open or is deleting it.
    OtherProcess,
    /// This process has it open; refuses a delete.
    OpenHere,
    /// This process holds it open alone; refuses any other open.
    OpenAloneHere,
    /// Another open in this process shares it; refuses holding it alone.
    SharedHere,
    /// This process is deleting it.
    DeletingHere,
}

impl SessionInUse {
    /// What holds the session.
    pub fn by(&self) -> InUseBy {
        self.by
    }
}

impl fmt::Display for SessionInUse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let id = short_id(&self.id);
        match self.by {
            InUseBy::OtherProcess => write!(
                formatter,
                "session '{id}' is open in another Rho process; close it there first"
            ),
            InUseBy::OpenHere => write!(formatter, "session '{id}' is open; close it first"),
            InUseBy::OpenAloneHere => write!(
                formatter,
                "session '{id}' is open here for one writer only; try again once it closes"
            ),
            InUseBy::SharedHere => write!(
                formatter,
                "session '{id}' is open here for another writer; try again once it closes"
            ),
            InUseBy::DeletingHere => write!(
                formatter,
                "session '{id}' is being deleted; refresh the session list"
            ),
        }
    }
}

impl std::error::Error for SessionInUse {}

fn lock_file_name(id: &str) -> String {
    format!(".{id}.active.lock")
}

/// Whether this process holds session `id`, saved under `cwd`'s workspace,
/// alone (see [`SessionLease::hold_alone`]), so no other open here would
/// get it.
pub fn is_held_alone(cwd: &Path, id: &str) -> anyhow::Result<bool> {
    let path = lock_path(&layout::session_root()?, cwd, id);
    let held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(held.get(&path).is_some_and(|lock| {
        matches!(
            lock.hold,
            Hold::Open {
                sharing: Sharing::Alone,
                ..
            }
        )
    }))
}

/// Whether this process holds session `id` open and would share it, as it does
/// for a subagent's run, but not for a person who reopened the subagent's
/// session.
pub(super) fn is_held_shared(session_root: &Path, cwd: &Path, id: &str) -> bool {
    let path = lock_path(session_root, cwd, id);
    let held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let lock = held.get(&path);
    lock.is_some_and(|lock| {
        matches!(
            lock.hold,
            Hold::Open {
                sharing: Sharing::Shared,
                ..
            }
        )
    })
}

/// The lock file of session `id` saved under `cwd`'s workspace, the same for
/// every name of `session_root`, which a process may use two of.
fn lock_path(session_root: &Path, cwd: &Path, id: &str) -> PathBuf {
    let root = RootSpelling::of(session_root);
    layout::session_dir_in_root(root.stored_root(), cwd).join(lock_file_name(id))
}

/// Recovery may only observe a store that is still present. Never create
/// the directory or lock whose absence would make a deleted unit ambiguous.
pub(super) fn lock_existing(session_root: &Path, cwd: &Path, id: &str) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path(session_root, cwd, id))?;
    fs2::FileExt::try_lock_exclusive(&file)?;
    Ok(file)
}

/// Takes the lease on session `id` for `purpose`, or refuses with
/// [`SessionInUse`] when another open or delete holds the session, in this
/// process or another.
pub(super) fn acquire(
    session_root: &Path,
    cwd: &Path,
    id: &str,
    purpose: LeasePurpose,
) -> anyhow::Result<SessionLease> {
    let path = lock_path(session_root, cwd, id);
    let in_use = |by| SessionInUse {
        id: id.to_owned(),
        by,
    };
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(lock) = held.get_mut(&path) {
        return match (lock.hold, purpose) {
            (
                Hold::Open {
                    holders,
                    sharing: Sharing::Shared,
                },
                LeasePurpose::Open,
            ) => {
                lock.hold = Hold::Open {
                    holders: holders.saturating_add(1),
                    sharing: Sharing::Shared,
                };
                Ok(SessionLease {
                    publication: lock.publication.clone(),
                    path,
                    id: id.to_owned(),
                })
            }
            (
                Hold::Open {
                    sharing: Sharing::Alone,
                    ..
                },
                LeasePurpose::Open,
            ) => Err(in_use(InUseBy::OpenAloneHere).into()),
            (Hold::Open { .. }, LeasePurpose::Delete) => Err(in_use(InUseBy::OpenHere).into()),
            (Hold::Delete, _) => Err(in_use(InUseBy::DeletingHere).into()),
        };
    }
    #[cfg(test)]
    BEFORE_LOCK_FILE.with(|hook| {
        if let Some(hook) = &*hook.borrow() {
            hook();
        }
    });
    let dir = layout::ensure_session_dir(session_root, cwd)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(lock_file_name(id)))?;
    layout::set_private_file_permissions(&file)?;
    if let Err(error) = fs2::FileExt::try_lock_exclusive(&file) {
        // fs2 reports contention as `WouldBlock` on Unix and as the raw
        // lock-violation error on Windows.
        let contended = error.kind() == std::io::ErrorKind::WouldBlock
            || error.raw_os_error() == fs2::lock_contended_error().raw_os_error();
        return Err(if contended {
            in_use(InUseBy::OtherProcess).into()
        } else {
            error.into()
        });
    }
    let hold = match purpose {
        LeasePurpose::Open => Hold::Open {
            holders: NonZeroUsize::MIN,
            sharing: Sharing::Shared,
        },
        LeasePurpose::Delete => Hold::Delete,
    };
    let publication = Arc::new(RwLock::new(()));
    held.insert(
        path.clone(),
        HeldLock {
            file,
            hold,
            publication: publication.clone(),
        },
    );
    Ok(SessionLease {
        publication,
        path,
        id: id.to_owned(),
    })
}

impl SessionLease {
    /// Independent cursors may append together, but a rename must not strand
    /// an open append handle on the old file. Always take the cursor first.
    pub(super) fn appending(&self) -> RwLockReadGuard<'_, ()> {
        self.publication
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn replacing(&self) -> RwLockWriteGuard<'_, ()> {
        self.publication
            .write()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds the session alone from now on: no other open in this process
    /// shares its lock until this lease and its clones close. Refused while
    /// another open here shares it, which an open that raced this lease's
    /// own is: whichever comes second is refused. Clones of this lease count
    /// as other opens, so hold it alone before cloning it.
    pub(crate) fn hold_alone(&self) -> Result<(), SessionInUse> {
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        let lock = held
            .get_mut(&self.path)
            .expect("a live lease's lock is held");
        match lock.hold {
            Hold::Open { holders, .. } if holders == NonZeroUsize::MIN => {
                lock.hold = Hold::Open {
                    holders,
                    sharing: Sharing::Alone,
                };
                Ok(())
            }
            Hold::Open { .. } => Err(SessionInUse {
                id: self.id.clone(),
                by: InUseBy::SharedHere,
            }),
            Hold::Delete => unreachable!("a delete lease is never held alone"),
        }
    }

    /// Starts a save, before it first writes the session's file.
    pub(super) fn saving(&self) -> Saving<'_> {
        Saving {
            lease: self,
            wrote_row: false,
        }
    }

    /// A duplicate of the leased handle, standing in for one a child process
    /// inherits between fork and exec.
    #[cfg(test)]
    pub(crate) fn inherited_handle_for_tests(&self) -> File {
        let held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        held[&self.path].file.try_clone().unwrap()
    }
}

/// A save under way. Dropped without [`Self::wrote_row`], as when the save
/// fails or panics, it takes the session out of [`FOLLOWED`]: a failed save
/// can still have changed the file. Borrows the lease, so the session can't
/// close before it ends and be put back after.
pub(super) struct Saving<'a> {
    lease: &'a SessionLease,
    wrote_row: bool,
}

impl Saving<'_> {
    pub(super) fn wrote_row(mut self) {
        self.wrote_row = true;
    }
}

impl Drop for Saving<'_> {
    fn drop(&mut self) {
        let mut followed = FOLLOWED.lock().unwrap_or_else(PoisonError::into_inner);
        if self.wrote_row {
            followed.insert(self.lease.path.clone());
        } else {
            followed.remove(&self.lease.path);
        }
    }
}

impl Clone for SessionLease {
    fn clone(&self) -> Self {
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        let lock = held
            .get_mut(&self.path)
            .expect("a live lease's lock is held");
        match lock.hold {
            Hold::Open { holders, sharing } => {
                lock.hold = Hold::Open {
                    holders: holders.saturating_add(1),
                    sharing,
                };
            }
            Hold::Delete => unreachable!("a delete lease is never cloned"),
        }
        Self {
            publication: self.publication.clone(),
            path: self.path.clone(),
            id: self.id.clone(),
        }
    }
}

impl Drop for SessionLease {
    fn drop(&mut self) {
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        let Entry::Occupied(mut lock) = held.entry(std::mem::take(&mut self.path)) else {
            debug_assert!(false, "a live lease's lock is held");
            return;
        };
        let remaining = match lock.get().hold {
            Hold::Open { holders, sharing } => {
                NonZeroUsize::new(holders.get() - 1).map(|holders| (holders, sharing))
            }
            Hold::Delete => None,
        };
        match remaining {
            Some((holders, sharing)) => lock.get_mut().hold = Hold::Open { holders, sharing },
            None => {
                FOLLOWED
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(lock.key());
                let _ = fs2::FileExt::unlock(&lock.remove().file);
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Runs in an open of this thread, before it first touches the disk.
    pub(super) static BEFORE_LOCK_FILE: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
#[path = "lease_tests.rs"]
mod tests;
