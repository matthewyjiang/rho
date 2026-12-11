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
    /// A bridge's process that ran when the record was written, which is
    /// all an earlier rho reads. One missing from `listening` is an
    /// earlier rho's bridge, which said nothing of where it listens.
    pid: u32,
    /// Where the bridges on this rho home listen. Absent from the record
    /// of a bridge an earlier rho started.
    #[serde(default)]
    listening: Vec<Listener>,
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
    /// A bridge an earlier rho started, which said nothing of where it
    /// listens, so counts wherever it does.
    pub(super) earlier: Option<u32>,
    /// The bridges that said where they listen.
    pub(super) listening: Vec<Listener>,
}

impl Recorded {
    /// The pids of the bridges it names.
    fn pids(&self) -> impl Iterator<Item = u32> + '_ {
        self.earlier
            .into_iter()
            .chain(self.listening.iter().map(|listener| listener.pid))
    }

    /// Whether a bridge it names runs.
    fn runs(&self) -> bool {
        self.pids().any(process_runs)
    }

    /// The pid of a bridge that runs and listens on `address`, or of an
    /// earlier rho's, which said nothing of where it listens.
    pub(super) fn serving(&self, address: SocketAddr) -> Option<u32> {
        self.listening_on(address)
            .or_else(|| self.earlier.filter(|pid| process_runs(*pid)))
    }

    /// The pid of a bridge that runs and said it listens on `address`.
    pub(super) fn listening_on(&self, address: SocketAddr) -> Option<u32> {
        self.listeners_on(address).next()
    }

    /// The pids of every bridge that runs and said it listens on `address`:
    /// one a stale record names, whose pid the OS gave to another process,
    /// as well as the bridge that serves there.
    pub(super) fn listeners_on(&self, address: SocketAddr) -> impl Iterator<Item = u32> + '_ {
        self.listening
            .iter()
            .filter(move |listener| listener.address == address && process_runs(listener.pid))
            .map(|listener| listener.pid)
    }

    /// Where a bridge that runs listens for other machines: the address off
    /// loopback it recorded, the first where it recorded several. A
    /// bridge on loopback serves this machine alone, and an earlier rho's
    /// said nowhere. Only where setup has no service manager does a bridge
    /// count by its record alone ([`super::by_hand`]).
    #[cfg(any(not(any(target_os = "linux", target_os = "macos", windows)), test))]
    pub(super) fn reachable(&self) -> Option<SocketAddr> {
        self.listening
            .iter()
            .find(|listener| {
                !listener.address.ip().to_canonical().is_loopback() && process_runs(listener.pid)
            })
            .map(|listener| listener.address)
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
    let others = |pid| !ours(pid) && process_runs(pid);
    let (earlier, mut listeners) = match recorded(state_dir)? {
        Some(recorded) => {
            if let Some(pid) = recorded.pids().find(|pid| others(*pid)) {
                if recorded.backend != backend {
                    anyhow::bail!(
                        "another bridge on this rho home (pid {pid}) reads its tokens from the {} credential store, and this one would read the {} store; stop that one, or start this one with the same RHO_CREDENTIAL_STORE and --config",
                        recorded.backend.as_str(),
                        backend.as_str()
                    );
                }
            }
            let earlier = recorded.earlier.filter(|pid| others(*pid));
            let listeners: Vec<Listener> = recorded
                .listening
                .into_iter()
                .filter(|listener| others(listener.pid))
                .collect();
            (earlier, listeners)
        }
        None => (None, Vec::new()),
    };
    listeners.push(Listener {
        pid: bridge.pid,
        address: listening,
    });
    // An earlier rho's bridge that runs stays out of the listeners, so it
    // keeps counting wherever it listens; else the first listener, which
    // runs.
    let pid = earlier.unwrap_or(listeners[0].pid);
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
    let listening = record.listening;
    let earlier =
        Some(record.pid).filter(|pid| listening.iter().all(|listener| listener.pid != *pid));
    Ok(Some(Recorded {
        backend,
        earlier,
        listening,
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
