//! Keeps another Rho from moving the Rho home's folders under a process that
//! holds their paths for long.
//!
//! A daemon moves folders as it starts, with the daemon's own lock and
//! this one held alone. So a process that writes them without the daemon, or
//! outlives one, holds a share of this lock: `rho run`, a workflow run from
//! the terminal, `rho plugins` and `rho mcp serve`.

use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

use rho_providers::{file_lock::FileLock, paths::KEPT_IN_STATE};

/// A share of the lock, until dropped.
#[must_use]
pub struct HomeLock {
    _lock: Option<FileLock>,
}

/// Takes a share of the lock of `rho_home`, waiting out a move under way.
/// Blocking. Take it before asking where anything in the home is. A home
/// where it can't be taken, such as a read-only one, is used without.
pub fn share(rho_home: &Path) -> HomeLock {
    let lock = open(rho_home)
        .and_then(FileLock::acquire_shared)
        .inspect_err(|error| tracing::warn!(%error, "could not lock the Rho home"))
        .ok();
    HomeLock { _lock: lock }
}

fn open(rho_home: &Path) -> io::Result<File> {
    let state = rho_home.join("state");
    rho_atomic_file::create_private_dir(&state)?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.join("home.lock"))
}

/// Moves what an older Rho left at the top of `rho_home` into `state/`. Only
/// for a daemon that starts: none may run. What can't be moved now, as while
/// another process shares the lock or, on Windows, has a file open in the
/// folder, is used where it is until a later try.
pub fn move_into_state(rho_home: &Path) {
    let old: Vec<_> = KEPT_IN_STATE
        .into_iter()
        .filter(|name| rho_home.join(name).exists())
        .collect();
    if old.is_empty() {
        return;
    }
    let _alone = match open(rho_home).and_then(FileLock::try_acquire) {
        Ok(lock) => lock,
        Err(error) => {
            tracing::info!(%error, "could not tidy the Rho home now");
            return;
        }
    };
    for name in old {
        let (old, new) = (rho_home.join(name), rho_home.join("state").join(name));
        if new.exists() {
            continue;
        }
        if let Err(error) = std::fs::rename(&old, &new) {
            tracing::warn!(%error, "could not move {} into state", old.display());
        }
    }
}

#[cfg(test)]
#[path = "home_lock_tests.rs"]
mod tests;
