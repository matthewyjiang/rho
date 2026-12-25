//! One private record for each server that runs: `<id>.json` in a directory
//! of theirs, and the lock beside it that says the server still runs.
//!
//! A server takes `<id>.lock` before it writes `<id>.json` and holds it
//! until it exits; the OS lets go of it when the process dies however it
//! dies, and on the `exec` of an upgrade in place, which starts a new
//! record. So a reader that can take a record's lock has found a server
//! that is gone, and skips it. A server that stops cleanly removes its
//! files; each new one sweeps away the files of those that did not.

use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

use anyhow::Context;
use fs2::FileExt;
use serde::{de::DeserializeOwned, Serialize};

use crate::config_writer::{write_bytes_atomically_with_durability, WriteDurability};

const RECORD: &str = "json";
const LOCK: &str = "lock";

/// A running server's record on disk, with its lock held, until dropped.
#[derive(Debug)]
pub(crate) struct Registration {
    record: PathBuf,
    lock_path: PathBuf,
    /// Held, which tells readers the server runs.
    _lock: File,
}

impl Registration {
    /// Records `record` as server `id`'s in `servers`, readable by this user
    /// alone from the start, after sweeping away the records of servers that
    /// are gone. `id` is unique to the process.
    pub(crate) fn register(
        servers: &Path,
        id: &str,
        record: &impl Serialize,
    ) -> anyhow::Result<Self> {
        crate::daemon::create_private_dir(servers)
            .with_context(|| format!("could not create {}", servers.display()))?;
        sweep(servers);
        let lock_path = servers.join(format!("{id}.{LOCK}"));
        let lock = open_lock(&lock_path)?;
        if !try_lock(&lock).with_context(|| format!("could not lock {}", lock_path.display()))? {
            anyhow::bail!("{} is locked by another server", lock_path.display());
        }
        let path = servers.join(format!("{id}.{RECORD}"));
        let mut contents = serde_json::to_vec_pretty(record)?;
        contents.push(b'\n');
        write_bytes_atomically_with_durability(&path, &contents, WriteDurability::Replaceable)
            .with_context(|| format!("could not write {}", path.display()))?;
        Ok(Self {
            record: path,
            lock_path,
            _lock: lock,
        })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // The record first: a reader that sees it with its lock gone
        // skips it all the same.
        for path in [&self.record, &self.lock_path] {
            if let Err(error) = fs::remove_file(path) {
                tracing::debug!(path = %path.display(), %error, "could not remove a server's record");
            }
        }
    }
}

/// The record of a server that runs, or may.
pub(crate) struct Running<T> {
    pub(crate) path: PathBuf,
    /// Fails where the record or its lock does not read. Its message can
    /// quote the record.
    pub(crate) record: anyhow::Result<T>,
}

/// The records of the servers running now in `servers`, in no order. Changes
/// nothing.
pub(crate) fn running<T: DeserializeOwned>(servers: &Path) -> anyhow::Result<Vec<Running<T>>> {
    let running = records(servers)?.into_iter().filter_map(|(path, lock)| {
        let record = match runs(&lock) {
            Ok(false) => return None,
            // `None` for one that stopped since.
            Ok(true) => read(&path).transpose()?,
            Err(error) => Err(error.into()),
        };
        Some(Running { path, record })
    });
    Ok(running.collect())
}

/// Each record in `servers`, with its lock's path.
fn records(servers: &Path) -> anyhow::Result<Vec<(PathBuf, PathBuf)>> {
    let entries = match fs::read_dir(servers) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("could not read {}", servers.display()))
        }
    };
    Ok(entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == RECORD)
        })
        .map(|path| {
            let lock_path = path.with_extension(LOCK);
            (path, lock_path)
        })
        .collect())
}

/// Whether the server whose lock is at `lock_path` still runs: something
/// holds the lock. A missing lock is a server that is gone.
fn runs(lock_path: &Path) -> io::Result<bool> {
    let lock = match OpenOptions::new().read(true).write(true).open(lock_path) {
        Ok(lock) => lock,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    // Taken, it is let go of as `lock` drops.
    Ok(!try_lock(&lock)?)
}

/// The record at `path`; `None` when there is none any more.
fn read<T: DeserializeOwned>(path: &Path) -> anyhow::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Removes the records, and their locks, of the servers in `servers` that
/// are gone. A record that cannot be removed stays, and still reads as
/// gone.
pub(crate) fn sweep(servers: &Path) {
    let Ok(records) = records(servers) else {
        return;
    };
    for (path, lock_path) in records {
        if matches!(runs(&lock_path), Ok(false)) {
            // Ids are never reused, so no server takes these again.
            for path in [&path, &lock_path] {
                if let Err(error) = fs::remove_file(path) {
                    if error.kind() != io::ErrorKind::NotFound {
                        tracing::debug!(path = %path.display(), %error, "could not remove a stopped server's record");
                    }
                }
            }
        }
    }
}

fn open_lock(path: &Path) -> anyhow::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .with_context(|| format!("could not open {}", path.display()))
}

/// Takes `file`'s exclusive lock if nothing holds it: whether it did.
fn try_lock(file: &File) -> io::Result<bool> {
    match FileExt::try_lock_exclusive(file) {
        Ok(()) => Ok(true),
        Err(error)
            if error.kind() == io::ErrorKind::WouldBlock
                || error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "running_records_tests.rs"]
mod tests;
