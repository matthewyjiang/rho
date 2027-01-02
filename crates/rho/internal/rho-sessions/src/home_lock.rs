//! Keeps another Rho from moving the Rho home's folders under a process that
//! holds their paths for long.
//!
//! A daemon moves folders as it starts, with the daemon's own lock and
//! this one held alone. So a process that writes them without the daemon, or
//! outlives one, holds a share of this lock: `rho run`, a workflow run from
//! the terminal, and `rho mcp serve`.

use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

use rho_providers::paths::KEPT_IN_STATE;

/// The lock, or a share of it, until dropped.
#[must_use]
pub struct HomeLock {
    file: Option<File>,
}

impl Drop for HomeLock {
    /// Closing the file isn't enough: a child process that is just starting
    /// still has it open.
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            let _ = fs2::FileExt::unlock(file);
        }
    }
}

/// Takes a share of the lock of `rho_home`, waiting out a move under way.
/// Blocking. Take it before asking where anything in the home is. A home
/// where it can't be taken, such as a read-only one, is used without.
pub fn share(rho_home: &Path) -> HomeLock {
    let file = open(rho_home)
        .and_then(|file| fs2::FileExt::lock_shared(&file).map(|()| file))
        .inspect_err(|error| tracing::warn!(%error, "could not lock the Rho home"))
        .ok();
    HomeLock { file }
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
    let alone =
        open(rho_home).and_then(|file| fs2::FileExt::try_lock_exclusive(&file).map(|()| file));
    let _alone = match alone {
        Ok(file) => HomeLock { file: Some(file) },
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
mod tests {
    use std::fs;

    use pretty_assertions::assert_eq;

    use super::*;

    // Covers: a folder moves under a process that holds its path, never moves
    // once that process ended, or replaces what `state/` already has.
    // Owner: the Rho home's lock
    #[test]
    fn a_home_is_tidied_only_while_nobody_shares_it() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let read = |name: &str| fs::read_to_string(home.join(name)).ok();
        let shared = share(home);
        fs::write(home.join("plugins.toml"), "old").unwrap();
        fs::create_dir(home.join("logs")).unwrap();
        fs::create_dir(home.join("state/logs")).unwrap();

        move_into_state(home);
        assert_eq!(read("plugins.toml").as_deref(), Some("old"));

        drop(shared);
        move_into_state(home);
        assert_eq!(read("plugins.toml"), None);
        assert_eq!(read("state/plugins.toml").as_deref(), Some("old"));
        assert!(home.join("logs").exists());
    }
}
