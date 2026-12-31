//! Which credential store the bridge reads its tokens from, as the bridge
//! records it for the daemon (`rho/device/*`).
//!
//! A bridge of its own picks its store as every rho process does, from its
//! `RHO_CREDENTIAL_STORE` and `--config`, and one the daemon serves may have
//! one in `network.json`. So the daemon's own store may be another one. Pairing, listing and revoking a device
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
//! A daemon that listens on the network itself records itself the same way,
//! as the bridge it then is, and takes that back as it stops serving
//! ([`withdraw`]): a restart keeps its pid, and the rho it restarts onto may
//! not listen.
//!
//! A pid the OS gave to another process since reads as running, as
//! `process_runs` says, keeping a stale record until that process exits.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use anyhow::Context as _;
use rho_providers::credentials::{
    CredentialResult, CredentialStore, CredentialStoreBackend, FileCredentialStore,
};
use serde::{Deserialize, Serialize};

use crate::update::process_runs;
use rho_sessions::credential_store::under_way;

/// The record's file in the daemon's state directory
/// ([`rho_daemon_link::daemon::DaemonPaths::state_dir`]).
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

/// The pid of a record that no bridge wrote as running: no process has it,
/// as every rho that reads the record finds.
const NOBODY: u32 = 0;

/// Records that the `bridge` reads its tokens from its store, unless
/// another running bridge recorded the same store, and that it listens on
/// each address of `listening` and no other; refused when one recorded
/// another store. Bridges starting at once take turns, so two on different
/// stores never both find none running.
pub(crate) fn record(
    state_dir: &Path,
    bridge: Recording,
    listening: &[SocketAddr],
) -> anyhow::Result<()> {
    let backend = bridge.backend;
    let _lock = lock(state_dir)?;
    let ours = |pid| pid == bridge.pid || Some(pid) == bridge.predecessor;
    let others = |pid| !ours(pid) && process_runs(pid);
    let (earlier, mut listeners) = match read(state_dir)? {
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
    listeners.extend(listening.iter().map(|&address| Listener {
        pid: bridge.pid,
        address,
    }));
    write(state_dir, backend, earlier, listeners)
}

/// Takes back what the bridge running as `pid` recorded, for one that
/// stops serving while its process, or one that takes its pid over, runs
/// on: the daemon. The store it read stays named, as [`open_recorded`]
/// reads it once no bridge runs.
pub(crate) fn withdraw(state_dir: &Path, pid: u32) -> anyhow::Result<()> {
    let _lock = lock(state_dir)?;
    let Some(recorded) = read(state_dir)? else {
        return Ok(());
    };
    if recorded.pids().all(|recorded| recorded != pid) {
        return Ok(());
    }
    let others = |other: &u32| *other != pid;
    let listeners = recorded
        .listening
        .iter()
        .copied()
        .filter(|listener| others(&listener.pid))
        .collect();
    write(
        state_dir,
        recorded.backend,
        recorded.earlier.filter(others),
        listeners,
    )
}

fn lock_path(state_dir: &Path) -> PathBuf {
    path(state_dir).with_extension("lock")
}

/// The lock a change of the record holds for its read and its write,
/// released when the file drops, also if this process dies.
fn lock(state_dir: &Path) -> anyhow::Result<std::fs::File> {
    let lock = lock_path(state_dir);
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock)
        .with_context(|| format!("could not open {}", lock.display()))?;
    fs2::FileExt::lock_exclusive(&lock).context("could not lock the bridge's record")?;
    Ok(lock)
}

fn write(
    state_dir: &Path,
    backend: CredentialStoreBackend,
    earlier: Option<u32>,
    listening: Vec<Listener>,
) -> anyhow::Result<()> {
    // An earlier rho's bridge that runs stays out of the listeners, so it
    // keeps counting wherever it listens; else the first listener, which
    // runs.
    let pid = earlier
        .or_else(|| listening.first().map(|listener| listener.pid))
        .unwrap_or(NOBODY);
    let record = Record {
        credential_store: backend.as_str().to_owned(),
        pid,
        listening,
    };
    let path = path(state_dir);
    rho_atomic_file::write_atomically(&path, &serde_json::to_string(&record)?).with_context(|| {
        format!(
            "could not record the bridge's credential store in {}",
            path.display()
        )
    })
}

/// What the bridge recorded, whether or not it still runs; `None` when no
/// bridge has started on this rho home with a rho that records it.
pub(crate) fn recorded(state_dir: &Path) -> anyhow::Result<Option<Recorded>> {
    // While Windows replaces a file, whoever opens it can be refused or find
    // none there, so a read waits for a change under way. No lock file means
    // no change yet.
    let _lock = match std::fs::File::open(lock_path(state_dir)) {
        Ok(lock) => {
            fs2::FileExt::lock_shared(&lock).context("could not lock the bridge's record")?;
            Some(lock)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("could not open the lock of the bridge's record"),
    };
    read(state_dir)
}

/// [`recorded`], for a caller that holds the [`lock`].
fn read(state_dir: &Path) -> anyhow::Result<Option<Recorded>> {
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
    running(&rho_other_agents::paths::daemon_state_dir(rho_home))
}

/// The store the bridge running on `rho_home` reads its tokens from,
/// opened, as whatever acts on the bridge's devices must: `rho/device/*`
/// and push. `None` when no bridge that recorded one runs.
pub(crate) fn open(rho_home: &Path) -> anyhow::Result<Option<Arc<dyn CredentialStore>>> {
    running(&rho_other_agents::paths::daemon_state_dir(rho_home))?
        .map(|running| Ok(open_backend(rho_home, running.backend)?))
        .transpose()
}

/// The store the last bridge to start on `rho_home` read its tokens from,
/// opened, whether or not it still runs, as the links between machines
/// are kept beside its tokens and outlive a stopped bridge. `None` when no
/// bridge that records one has started there.
pub(crate) fn open_recorded(rho_home: &Path) -> anyhow::Result<Option<Arc<dyn CredentialStore>>> {
    recorded(&rho_other_agents::paths::daemon_state_dir(rho_home))?
        .map(|recorded| Ok(open_backend(rho_home, recorded.backend)?))
        .transpose()
}

/// The `backend` store of `rho_home`, whichever this process's config selects.
fn open_backend(
    rho_home: &Path,
    backend: CredentialStoreBackend,
) -> CredentialResult<Arc<dyn CredentialStore>> {
    Ok(match backend {
        CredentialStoreBackend::File => {
            under_way::watched(Arc::new(FileCredentialStore::with_rho_home(rho_home)?))
        }
        CredentialStoreBackend::Os => under_way::open(CredentialStoreBackend::Os)?,
    })
}

/// The `backend` store of `rho_home`, opened once something first asks it, and
/// tried again by the next that asks if that failed: a store that cannot be
/// opened as the daemon starts then fails as one that is locked does.
pub(crate) struct OpenedOnUse {
    rho_home: PathBuf,
    backend: CredentialStoreBackend,
    opened: OnceLock<Arc<dyn CredentialStore>>,
}

impl OpenedOnUse {
    pub(crate) fn new(rho_home: PathBuf, backend: CredentialStoreBackend) -> Self {
        Self {
            rho_home,
            backend,
            opened: OnceLock::new(),
        }
    }

    fn store(&self) -> CredentialResult<&dyn CredentialStore> {
        if self.opened.get().is_none() {
            // One that another opened meanwhile is as good.
            let _ = self.opened.set(open_backend(&self.rho_home, self.backend)?);
        }
        Ok(&**self.opened.get().expect("just opened"))
    }
}

impl CredentialStore for OpenedOnUse {
    fn renewal_gate(
        &self,
        account: &str,
    ) -> CredentialResult<rho_sessions::credential_store::RenewalGate> {
        self.store()?.renewal_gate(account)
    }

    fn environment_variable(&self, name: &str) -> Option<String> {
        self.store().ok()?.environment_variable(name)
    }

    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        self.store()?.get_secret(account)
    }

    fn get_secret_fresh(&self, account: &str) -> CredentialResult<Option<String>> {
        self.store()?.get_secret_fresh(account)
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        self.store()?.set_secret(account, secret)
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        self.store()?.delete_secret(account)
    }
}

#[cfg(test)]
#[path = "bridge_store_tests.rs"]
mod tests;
