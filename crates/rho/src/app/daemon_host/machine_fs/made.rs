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

/// The rho home's folders whose direct children are sessions' own.
const SESSION_ROOTS: [&str; 2] = ["leads", "scratch"];

/// The sessions' folders this daemon made and still may remove.
pub(in crate::app::daemon_host) struct MadeFolders {
    rho_home: PathBuf,
    folders: Mutex<Folders>,
}

#[derive(Default)]
struct Folders {
    /// Each by its resolved path, as a session's workspace is spelled, with
    /// the folder held open: while it is, no other folder can take its
    /// inode, so one put in its place never compares equal.
    made: HashMap<PathBuf, Handle>,
    /// How many sessions are opening in each folder, whose jobs do not name
    /// it yet.
    opening: HashMap<PathBuf, usize>,
}

/// What became of a dropped session's folder.
#[derive(Debug)]
pub(in crate::app::daemon_host) enum Discarded {
    Removed,
    /// Not a folder the daemon made, or another session uses it.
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
        let made = crate::paths::canonicalize(folder)
            .and_then(|path| Handle::from_path(&path).map(|handle| (path, handle)));
        let mut folders = self.lock();
        // A saved session's folder is never removed, so it need not be held
        // open any longer.
        folders
            .made
            .retain(|folder, _| !self.has_saved_session(folder));
        match made {
            Ok((path, handle)) => {
                folders.made.insert(path, handle);
            }
            Err(error) => {
                tracing::warn!(folder = %folder.display(), %error, "could not record a session's folder, so it stays if the session is dropped");
            }
        }
    }

    /// Leaves `folder`, by its resolved path, to its client from now on: the
    /// daemon neither removes it nor holds it open.
    pub(in crate::app::daemon_host) fn forget(&self, folder: &Path) {
        self.lock().made.remove(folder);
    }

    /// Keeps `folder` until the guard drops, for a session opening in it.
    pub(in crate::app::daemon_host) fn opening(&self, folder: &Path) -> OpeningIn<'_> {
        *self.lock().opening.entry(folder.to_owned()).or_default() += 1;
        OpeningIn {
            folders: self,
            folder: folder.to_owned(),
        }
    }

    /// Removes `folder`, the workspace of a session dropped unsaved, if the
    /// daemon made it, it is the same folder still, it is empty, and no
    /// other session uses it: none opening or saved in it, and none
    /// `named_by_a_job`. Never recursive. Blocking.
    pub(in crate::app::daemon_host) fn discard(
        &self,
        folder: &Path,
        named_by_a_job: impl FnOnce() -> bool,
    ) -> Discarded {
        // Held to the end, so no session starts opening in it meanwhile.
        let mut folders = self.lock();
        if !folders.made.contains_key(folder)
            || folders.opening.contains_key(folder)
            // After `opening`: a session's job names it before its guard drops.
            || named_by_a_job()
            || self.has_saved_session(folder)
        {
            return Discarded::Kept;
        }
        // Closed on return, whatever comes of it.
        let Some(made) = folders.made.remove(folder) else {
            return Discarded::Kept;
        };
        // Resolved again: a symlink may have taken its place, or a parent's.
        let same = crate::paths::canonicalize(folder).is_ok_and(|path| path == folder)
            && Handle::from_path(folder).is_ok_and(|now| now == made);
        if !same {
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
        let saved = crate::session::session_root_in(&self.rho_home)
            .join(crate::session::workspace_key(folder));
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
