//! The folders the daemon made for sessions, so it can remove the empty one
//! of a session dropped before it saved anything (#2512).
//!
//! What it may remove follows from what it made, never from where a folder
//! is or that it is empty: a person's own empty folder looks the same
//! (#2533). [`MadeFolders::record`] notes a folder `rho/fs/make_folder` made
//! right inside the rho home's `leads` or `scratch`, where clients make a
//! session's own folder. One it makes anywhere else is its client's to keep.
//!
//! In memory alone: a folder an earlier daemon made stays.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use same_file::Handle;

pub(super) use rho_other_agents::paths::LEADS;
/// The rho home's folders whose direct children are sessions' own.
const SESSION_ROOTS: [&str; 2] = [LEADS, "scratch"];

/// The sessions' folders this daemon made and still may remove.
pub(in crate::app::daemon_host) struct MadeFolders {
    rho_home: PathBuf,
    folders: Mutex<Folders>,
}

#[derive(Default)]
struct Folders {
    /// Each by its resolved path, as a session's workspace is spelled.
    made: HashMap<PathBuf, Made>,
    /// How many sessions are opening in each folder, whose jobs do not name
    /// it yet.
    opening: HashMap<PathBuf, usize>,
}

/// A folder the daemon made.
struct Made {
    /// The folder, held open: while it is, no other folder can take its
    /// inode, so one put in its place never compares equal.
    handle: Handle,
    /// Whether a session has opened in it. Until one has, no dropped
    /// session's folder is this one, though an earlier folder at its path
    /// may have been.
    opened: bool,
}

impl Made {
    /// Whether `path` still leads to this folder, through no symlink.
    fn is_at(&self, path: &Path) -> bool {
        rho_other_agents::paths::canonicalize(path).is_ok_and(|resolved| resolved == path)
            && Handle::from_path(path).is_ok_and(|now| now == self.handle)
    }
}

/// What became of a dropped session's folder.
#[derive(Debug)]
pub(in crate::app::daemon_host) enum Discarded {
    Removed,
    /// Not a folder the daemon made, or something uses it.
    Kept,
    /// The daemon made it, but could not remove it, as when it holds
    /// anything.
    Failed(io::Error),
}

impl MadeFolders {
    pub(in crate::app::daemon_host) fn new(rho_home: &Path) -> Self {
        Self {
            rho_home: rho_home.to_path_buf(),
            folders: Mutex::default(),
        }
    }

    /// Records `folder`, which the daemon just made in `root`, resolved, if
    /// it is a session's own. One that cannot be recorded stays for good.
    /// Blocking.
    pub(super) fn record(&self, root: &Path, folder: &Path) {
        // A `leads` that is a symlink resolves elsewhere, so nothing made
        // through it is recorded.
        let of_sessions = super::canonical(&self.rho_home)
            .is_ok_and(|home| SESSION_ROOTS.iter().any(|name| home.join(name) == root));
        if !of_sessions {
            return;
        }
        let made = rho_other_agents::paths::canonicalize(folder)
            .and_then(|path| Handle::from_path(&path).map(|handle| (path, handle)));
        match made {
            Ok((path, handle)) => {
                let made = Made {
                    handle,
                    opened: false,
                };
                self.lock().made.insert(path, made);
            }
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::machine_fs::made", folder = %folder.display(), %error, "could not record a session's folder, so it stays if the session is dropped");
            }
        }
    }

    /// Lets go of the folders it will never remove: those gone or replaced,
    /// and those a session is saved in. Blocking.
    pub(super) fn prune(&self) {
        self.lock()
            .made
            .retain(|folder, made| made.is_at(folder) && !self.has_saved_session(folder));
    }

    /// Leaves `folder`, by its resolved path, to its client from now on: the
    /// daemon neither removes it nor holds it open.
    pub(in crate::app::daemon_host) fn forget(&self, folder: &Path) {
        self.lock().made.remove(folder);
    }

    /// Keeps `folder` until the guard drops, for a session opening in it, and
    /// the worktree it may be in.
    pub(in crate::app::daemon_host) fn opening(&self, folder: &Path) -> OpeningIn<'_> {
        let mut folders = self.lock();
        *folders.opening.entry(folder.to_owned()).or_default() += 1;
        if let Some(made) = folders.made.get_mut(folder) {
            made.opened = true;
        }
        drop(folders);
        OpeningIn {
            folders: self,
            folder: folder.to_owned(),
            _in_worktree: rho_sessions::worktree::opening(folder),
        }
    }

    /// Removes `folder`, the workspace of a session dropped unsaved, if the
    /// daemon made it and a session opened in it, it is the same folder
    /// still, it is empty, and nothing uses it: no session is opening or
    /// saved in it, and it is not `in_use` otherwise. Never recursive.
    /// Blocking.
    pub(in crate::app::daemon_host) fn discard(
        &self,
        folder: &Path,
        in_use: impl FnOnce() -> bool,
    ) -> Discarded {
        // Held to the end, so no session starts opening in it meanwhile.
        let mut folders = self.lock();
        if !folders.made.get(folder).is_some_and(|made| made.opened)
            || folders.opening.contains_key(folder)
            // After `opening`: a session's job names it before its guard drops.
            || self.has_saved_session(folder)
            || in_use()
        {
            return Discarded::Kept;
        }
        // Closed on return, whatever comes of it.
        let Some(made) = folders.made.remove(folder) else {
            return Discarded::Kept;
        };
        if !made.is_at(folder) {
            return Discarded::Kept;
        }
        match std::fs::remove_dir(folder) {
            Ok(()) => Discarded::Removed,
            Err(error) => Discarded::Failed(error),
        }
    }

    /// Whether any session is saved in workspace `folder`, by a rho outside
    /// the daemon too, which no job names. One that cannot be told counts.
    fn has_saved_session(&self, folder: &Path) -> bool {
        let saved = rho_sessions::session::session_root_in(&self.rho_home)
            .join(rho_sessions::session::workspace_key(folder));
        match std::fs::read_dir(saved) {
            Ok(mut entries) => entries.next().is_some(),
            Err(error) => error.kind() != io::ErrorKind::NotFound,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Folders> {
        // Each map changes by one entry at a time, so a panic cannot leave
        // them half-changed.
        self.folders.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A session opening in a folder; see [`MadeFolders::opening`].
pub(in crate::app::daemon_host) struct OpeningIn<'a> {
    folders: &'a MadeFolders,
    folder: PathBuf,
    _in_worktree: rho_sessions::worktree::Opening,
}

impl Drop for OpeningIn<'_> {
    fn drop(&mut self) {
        let mut folders = self.folders.lock();
        if let Some(count) = folders.opening.get_mut(&self.folder) {
            *count -= 1;
            if *count == 0 {
                folders.opening.remove(&self.folder);
            }
        }
    }
}
