//! Keeps another Rho from moving the Rho home's folders under a process that
//! holds their paths for long.
//!
//! Rho 4.0 moves folders as its daemon starts, with the daemon's own lock and
//! this one held alone. So a process that writes them without the daemon, or
//! outlives one, holds a share of this lock: `rho run`, a workflow run from
//! the terminal, and the servers `rho daemon serve` and `rho mcp serve`.

use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

/// A share of the lock, until dropped.
#[must_use]
pub struct HomeLock {
    _file: Option<File>,
}

/// Takes a share of the lock of `rho_home`, waiting out a move under way.
/// Blocking. Take it before asking where anything in the home is. A home
/// where it can't be taken, such as a read-only one, is used without.
pub fn share(rho_home: &Path) -> HomeLock {
    let take = || -> io::Result<File> {
        let state = rho_home.join("state");
        rho_atomic_file::create_private_dir(&state)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(state.join("home.lock"))?;
        fs2::FileExt::lock_shared(&file)?;
        Ok(file)
    };
    let file = take()
        .inspect_err(|error| tracing::warn!(%error, "could not lock the Rho home"))
        .ok();
    HomeLock { _file: file }
}
