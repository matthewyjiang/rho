//! Which credential store the bridge reads its tokens from, as the bridge
//! records it for the daemon (`rho/device/*`).
//!
//! The bridge picks its store as every rho process does, from its own
//! `RHO_CREDENTIAL_STORE` and `--config`, which `rho daemon bridge setup`
//! writes into its service. The daemon does not inherit either (#1779), so
//! its own store may be another one. Pairing, listing and revoking a device
//! act on the bridge's tokens, so the daemon must act on the bridge's
//! store: a revoke in another store would answer `revoked` while the bridge
//! still accepted the token.
//!
//! So the bridge records the store it opened, and its pid, in the rho home
//! it serves, once it listens and before it takes a connection; the daemon
//! reads that record at each device call. It holds the backend only, as the
//! file store is the rho home's whichever process opens it. A bridge keeps
//! the store it opened until it stops, so the record is true while its pid
//! runs, and a record whose bridges all stopped names no store: the daemon
//! refuses rather than act on one no bridge reads. A second bridge leaves a
//! running one's store alone, and refuses to start when that one reads
//! another store, so every running bridge reads the recorded store.
//!
//! Each bridge also adds where it listens, with its pid, to the record's
//! [`Listener`]s, so the record runs while any of them does, and setup
//! learns a bridge serves an address without asking it (`self_check`).
//!
//! A pid the OS gave to another process since reads as running, as
//! `process_runs` says, keeping a stale record until that process exits.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Context as _;
use rho_providers::credentials::{
    open_credential_store, CredentialStore, CredentialStoreBackend, FileCredentialStore,
};
use serde::{Deserialize, Serialize};

use crate::update::process_runs;

/// The record's file in the daemon's state directory
/// ([`crate::daemon::DaemonPaths::state_dir`]).
const FILE: &str = "bridge-store.json";

/// The record as saved.
#[derive(Serialize, Deserialize)]
struct Record {
    /// [`CredentialStoreBackend::as_str`] of the bridge's store.
    credential_store: String,
    /// A bridge's process that runs, which is all an earlier rho reads.
    pid: u32,
    /// Where the bridges on this rho home listen. Absent from the record
    /// of a bridge an earlier rho started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    listening: Option<Vec<Listener>>,
}

/// A bridge, and where it listens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Listener {
    pub(super) pid: u32,
    pub(super) address: SocketAddr,
}

/// What a record says, read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recorded {
    pub(crate) backend: CredentialStoreBackend,
    pub(crate) pid: u32,
    /// `None` for a bridge an earlier rho started, which did not say.
    pub(super) listening: Option<Vec<Listener>>,
}

impl Recorded {
    /// The pids of the bridges it names.
    fn pids(&self) -> impl Iterator<Item = u32> + '_ {
        std::iter::once(self.pid)
            .chain(self.listening.iter().flatten().map(|listener| listener.pid))
    }

    /// Whether a bridge it names runs.
    fn runs(&self) -> bool {
        self.pids().any(process_runs)
    }

    /// Whether a bridge that runs listens on `address`. A bridge an
    /// earlier rho started said nothing, so it counts wherever it listens.
    pub(super) fn serves(&self, address: SocketAddr) -> bool {
        self.listening.as_ref().is_none_or(|listening| {
            listening
                .iter()
                .any(|listener| listener.address == address && process_runs(listener.pid))
        })
    }
}

fn path(state_dir: &Path) -> PathBuf {
    state_dir.join(FILE)
}

/// The bridge that records: the store it reads its tokens from, its own
/// pid, and the pid of the bridge it upgrades in place of
/// (`--predecessor`), whose record it takes over even while that one has
/// not exited yet.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Recording {
    pub(crate) backend: CredentialStoreBackend,
    pub(crate) pid: u32,
    pub(crate) predecessor: Option<u32>,
}

/// Records that the `bridge` reads its tokens from its store, unless
/// another running bridge recorded the same store, and that it listens on
/// `listening`; refused when one recorded another store. Bridges starting
/// at once take turns, so two on different stores never both find none
/// running.
pub(super) fn record(
    state_dir: &Path,
    bridge: Recording,
    listening: SocketAddr,
) -> anyhow::Result<()> {
    let backend = bridge.backend;
    let lock = path(state_dir).with_extension("lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock)
        .with_context(|| format!("could not open {}", lock.display()))?;
    // Held only for the check and the write, and released when `lock`
    // drops, also if this process dies.
    fs2::FileExt::lock_exclusive(&lock).context("could not lock the bridge's record")?;
    let ours = |pid| pid == bridge.pid || Some(pid) == bridge.predecessor;
    let recorded = recorded(state_dir)?;
    // Another bridge on this rho home that runs.
    let other = recorded.as_ref().and_then(|recorded| {
        let pid = recorded
            .pids()
            .find(|pid| !ours(*pid) && process_runs(*pid))?;
        Some((recorded.backend, pid))
    });
    let pid = match other {
        Some((other, pid)) if other == backend => pid,
        Some((other, pid)) => anyhow::bail!(
            "another bridge on this rho home (pid {pid}) reads its tokens from the {} credential store, and this one would read the {} store; stop that one, or start this one with the same RHO_CREDENTIAL_STORE and --config",
            other.as_str(),
            backend.as_str()
        ),
        None => bridge.pid,
    };
    let listeners = match recorded {
        // An earlier rho's bridge, which runs and said nothing of where,
        // keeps counting wherever it listens until it stops.
        Some(Recorded {
            pid: earlier,
            listening: None,
            ..
        }) if !ours(earlier) && process_runs(earlier) => None,
        recorded => {
            let mut found: Vec<Listener> = recorded
                .and_then(|recorded| recorded.listening)
                .unwrap_or_default()
                .into_iter()
                .filter(|listener| !ours(listener.pid) && process_runs(listener.pid))
                .collect();
            found.push(Listener {
                pid: bridge.pid,
                address: listening,
            });
            Some(found)
        }
    };
    let record = Record {
        credential_store: backend.as_str().to_owned(),
        pid,
        listening: listeners,
    };
    let path = path(state_dir);
    crate::config_writer::write_atomically(&path, &serde_json::to_string(&record)?).with_context(
        || {
            format!(
                "could not record the bridge's credential store in {}",
                path.display()
            )
        },
    )
}

/// What the bridge recorded, whether or not it still runs; `None` when no
/// bridge has started on this rho home with a rho that records it.
pub(crate) fn recorded(state_dir: &Path) -> anyhow::Result<Option<Recorded>> {
    let path = path(state_dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("could not read {}", path.display()))
        }
    };
    let damaged = || {
        format!(
            "{} is damaged; restart the bridge to record it again",
            path.display()
        )
    };
    let record: Record = serde_json::from_str(&text).with_context(damaged)?;
    let backend = CredentialStoreBackend::parse(&record.credential_store).with_context(damaged)?;
    Ok(Some(Recorded {
        backend,
        pid: record.pid,
        listening: record.listening,
    }))
}

/// What the bridges recorded while one still runs; `None` when none does.
fn running(state_dir: &Path) -> anyhow::Result<Option<Recorded>> {
    Ok(recorded(state_dir)?.filter(Recorded::runs))
}

/// What the bridges on `rho_home` recorded while one runs; `None` when
/// none does.
pub(super) fn running_on(rho_home: &Path) -> anyhow::Result<Option<Recorded>> {
    running(&crate::daemon::state_dir(rho_home))
}

/// The store the bridge running on `rho_home` reads its tokens from,
/// opened, as whatever acts on the bridge's devices must: `rho/device/*`
/// and push. `None` when no bridge that recorded one runs.
pub(crate) fn open(rho_home: &Path) -> anyhow::Result<Option<Arc<dyn CredentialStore>>> {
    running(&crate::daemon::state_dir(rho_home))?
        .map(|running| open_backend(rho_home, running.backend))
        .transpose()
}

/// The store the last bridge to start on `rho_home` read its tokens from,
/// opened, whether or not it still runs, as the links between machines
/// are kept beside its tokens and outlive a stopped bridge. `None` when no
/// bridge that records one has started there.
pub(crate) fn open_recorded(rho_home: &Path) -> anyhow::Result<Option<Arc<dyn CredentialStore>>> {
    recorded(&crate::daemon::state_dir(rho_home))?
        .map(|recorded| open_backend(rho_home, recorded.backend))
        .transpose()
}

fn open_backend(
    rho_home: &Path,
    backend: CredentialStoreBackend,
) -> anyhow::Result<Arc<dyn CredentialStore>> {
    Ok(match backend {
        CredentialStoreBackend::File => Arc::new(FileCredentialStore::with_rho_home(rho_home)?),
        CredentialStoreBackend::Os => open_credential_store(CredentialStoreBackend::Os)?,
    })
}

#[cfg(test)]
#[path = "bridge_store_tests.rs"]
mod tests;
