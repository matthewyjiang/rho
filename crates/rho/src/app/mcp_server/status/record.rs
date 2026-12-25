//! `servers/<id>.json`: one running server's record, and the lock beside it
//! that says it still runs.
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
use rho_providers::credentials::CredentialStoreBackend;
use serde::{Deserialize, Serialize};

use crate::config_writer::{write_bytes_atomically_with_durability, WriteDurability};

/// The records' directory, under `<rho home>/mcp-serve`.
const SERVERS: &str = "servers";
const RECORD: &str = "json";
const LOCK: &str = "lock";

/// What one running server records about itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ServerRecord {
    #[serde(flatten)]
    pub(crate) transport: RecordedTransport,
    pub(crate) pid: u32,
    /// Unix time, in seconds.
    pub(crate) started_at: u64,
}

/// How a server's clients reach it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case")]
pub(crate) enum RecordedTransport {
    Stdio,
    Http {
        /// The URL it serves on, as it printed it.
        url: String,
        /// `CredentialStoreBackend::as_str` of the store it reads its tokens
        /// from until it stops. Absent from an earlier rho's record.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential_store: Option<String>,
    },
}

/// A running server's record on disk, with its lock held, until dropped.
#[derive(Debug)]
pub(crate) struct Registration {
    record: PathBuf,
    lock_path: PathBuf,
    /// Held, which tells readers the server runs.
    _lock: File,
}

impl Registration {
    /// Records `record` as server `id`'s in `dir`, `<rho home>/mcp-serve`,
    /// after sweeping away the records of servers that are gone. `id` is
    /// unique to the process.
    pub(crate) fn register(dir: &Path, id: &str, record: &ServerRecord) -> anyhow::Result<Self> {
        let servers = dir.join(SERVERS);
        crate::daemon::create_private_dir(&servers)
            .with_context(|| format!("could not create {}", servers.display()))?;
        sweep(&servers);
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
                tracing::debug!(path = %path.display(), %error, "could not remove an MCP server record");
            }
        }
    }
}

/// The records of the servers running now in `dir`, `<rho home>/mcp-serve`,
/// oldest first. Changes nothing.
pub(crate) fn running(dir: &Path) -> anyhow::Result<Vec<ServerRecord>> {
    Ok(survey(dir)?.0)
}

/// [`running`], and how many more run, or may, whose record or lock does not
/// read, which the log says.
fn survey(dir: &Path) -> anyhow::Result<(Vec<ServerRecord>, usize)> {
    let mut running = Vec::new();
    let mut unread = 0;
    for (path, lock_path) in records(&dir.join(SERVERS))? {
        let record = match runs(&lock_path) {
            Ok(false) => continue,
            Ok(true) => read(&path),
            Err(error) => Err(error.into()),
        };
        match record {
            Ok(Some(record)) => running.push(record),
            // It stopped since.
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(path = %path.display(), error = %format!("{error:#}"), "could not read an MCP server record");
                unread += 1;
            }
        }
    }
    running.sort_by_key(|record: &ServerRecord| (record.started_at, record.pid));
    Ok((running, unread))
}

/// An HTTP server that runs now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunningHttp {
    pub(crate) url: String,
    pub(crate) pid: u32,
    /// The store it reads its tokens from, which whatever changes them must
    /// write to. `None` where its record does not say, as an earlier rho's,
    /// or names one this rho does not know.
    pub(crate) credential_store: Option<CredentialStoreBackend>,
}

/// The HTTP servers running now, as far as they say so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunningHttpServers {
    /// Oldest first: one for each address of the daemon's own, whose pid is
    /// the daemon's, and each `rho mcp serve --http`.
    pub(crate) servers: Vec<RunningHttp>,
    /// How many more servers run, or may, whose record does not read.
    pub(crate) unread: usize,
}

/// The HTTP servers running now in `dir`, `<rho home>/mcp-serve`. One can
/// still accept a token and be in neither count: one that could not record
/// itself, or that restarts just now. So this says where a new token opens
/// something, but never that a revoked one is refused everywhere. Changes
/// nothing. Blocking.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the token commands read it next")
)]
pub(crate) fn running_http(dir: &Path) -> anyhow::Result<RunningHttpServers> {
    let (running, unread) = survey(dir)?;
    let http = running
        .into_iter()
        .filter_map(|server| match server.transport {
            RecordedTransport::Stdio => None,
            RecordedTransport::Http {
                url,
                credential_store,
            } => Some(RunningHttp {
                url,
                pid: server.pid,
                credential_store: credential_store
                    .and_then(|store| CredentialStoreBackend::parse(&store).ok()),
            }),
        });
    Ok(RunningHttpServers {
        servers: http.collect(),
        unread,
    })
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

/// The record at `path`; `None` when there is none.
fn read(path: &Path) -> anyhow::Result<Option<ServerRecord>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Removes the records, and their locks, of the servers in `servers` that
/// are gone. A record that cannot be removed stays, and still reads as
/// gone.
fn sweep(servers: &Path) {
    let Ok(records) = records(servers) else {
        return;
    };
    for (path, lock_path) in records {
        if matches!(runs(&lock_path), Ok(false)) {
            // Ids are never reused, so no server takes these again.
            for path in [&path, &lock_path] {
                if let Err(error) = fs::remove_file(path) {
                    if error.kind() != io::ErrorKind::NotFound {
                        tracing::debug!(path = %path.display(), %error, "could not remove a stopped MCP server's record");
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
#[path = "record_tests.rs"]
mod tests;
