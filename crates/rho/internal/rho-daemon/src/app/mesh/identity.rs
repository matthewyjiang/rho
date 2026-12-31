//! The daemon's identity: a [`DaemonId`] made once per rho home, and the
//! name its machine goes by. Both live in `<rho home>/daemon/identity.json`,
//! so the id outlives restarts, upgrades and host renames, and other
//! machines can keep naming this one by it. A running daemon holds it as a
//! [`ThisMachine`], which a person renames (`rho/mesh/rename`).

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

use anyhow::Context;
use rho_protocol::{DaemonId, DaemonIdentity, SessionAddress};
use serde::{Deserialize, Serialize};

use rho_sessions::app::session_address::Addressed;

/// The file's name in the daemon's state directory.
const FILE: &str = "identity.json";

/// What the file holds.
#[derive(Debug, Serialize, Deserialize)]
struct Stored {
    id: DaemonId,
    /// The name a person gave the machine; absent, it goes by its host
    /// name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

/// The identity kept in `state_dir`, made there first if it has none, named
/// by `host_name` unless a person named it. A file it cannot read is an
/// error, never replaced: a new id would orphan every machine that knows
/// the old one.
///
/// The daemon calls it holding the daemon lock, so no other start races it;
/// concurrent calls still agree, as each writes a whole file aside and
/// moves it in only where none exists, then reads back whichever won.
pub(crate) fn load_or_create(
    state_dir: &Path,
    host_name: impl FnOnce() -> String,
) -> anyhow::Result<DaemonIdentity> {
    let path = state_dir.join(FILE);
    let unreadable = || {
        format!(
            "could not read the daemon's identity in {}; move the file aside to start with a new id",
            path.display()
        )
    };
    let stored = match read(&path).with_context(unreadable)? {
        Some(stored) => stored,
        None => {
            create(state_dir, &path).with_context(|| {
                format!("could not save the daemon's identity in {}", path.display())
            })?;
            read(&path)
                .with_context(unreadable)?
                .context("the daemon's identity vanished as it was saved")?
        }
    };
    let name = stored.name.unwrap_or_else(host_name);
    Ok(DaemonIdentity::new(stored.id, name))
}

/// The identity kept in `state_dir`, named as [`load_or_create`] names it;
/// `None` while the daemon has made none there. Never makes one: the
/// bridge reads it so, as only the daemon, holding its lock, makes it.
pub(crate) fn load(
    state_dir: &Path,
    host_name: impl FnOnce() -> String,
) -> anyhow::Result<Option<DaemonIdentity>> {
    let path = state_dir.join(FILE);
    let stored = read(&path)
        .with_context(|| format!("could not read the daemon's identity in {}", path.display()))?;
    Ok(stored.map(|stored| DaemonIdentity::new(stored.id, stored.name.unwrap_or_else(host_name))))
}

/// The longest name a person may give the machine, in characters: as long
/// as a device's token name may be, which a name sits beside in lists.
const MAX_NAME_CHARS: usize = crate::app::http_guard::NAME_MAX;

/// A name a person gave the machine: trimmed, 1 to [`MAX_NAME_CHARS`]
/// characters, none of them control characters, which a terminal would
/// act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MachineName(String);

impl MachineName {
    /// The name a person asked for, trimmed; why it is refused otherwise.
    pub(crate) fn parse(name: &str) -> Result<Self, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("a machine's name can't be empty".to_owned());
        }
        let chars = name.chars().count();
        if chars > MAX_NAME_CHARS {
            return Err(format!(
                "a machine's name is at most MAX_NAME_CHARS ({MAX_NAME_CHARS}) characters; {name:?} has {chars}"
            ));
        }
        if name.chars().any(char::is_control) {
            return Err(format!(
                "a machine's name can't hold control characters: {name:?}"
            ));
        }
        Ok(Self(name.to_owned()))
    }
}

/// The daemon's identity as it runs: what every hello, status and link
/// names, kept in `state_dir`'s file, which a rename rewrites first.
#[derive(Clone, Debug)]
pub(crate) struct ThisMachine {
    state_dir: PathBuf,
    current: Arc<RwLock<DaemonIdentity>>,
}

impl ThisMachine {
    /// The daemon `identity`, kept in `state_dir`, as [`load_or_create`]
    /// made or read it there.
    pub(crate) fn new(state_dir: PathBuf, identity: DaemonIdentity) -> Self {
        Self {
            state_dir,
            current: Arc::new(RwLock::new(identity)),
        }
    }

    /// The daemon's state directory, where it keeps its identity.
    pub(crate) fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    /// The identity now.
    pub(crate) fn identity(&self) -> DaemonIdentity {
        self.current
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// How this daemon names the session at `address`, which a peer sent:
    /// an address naming this daemon, as a peer may echo back, is always
    /// one of its own sessions, never another machine's. `None` for an
    /// address naming this daemon with an id no session could have.
    pub(crate) fn addressed(&self, address: SessionAddress) -> Option<Addressed> {
        if address.machine != self.identity().id {
            return Some(Addressed::There(address));
        }
        rho_sdk::SessionId::from_string(address.session.as_str())
            .ok()
            .map(Addressed::Here)
    }

    /// Names the machine `name`, keeping its id: saved first, so a rename
    /// that answered outlives a restart, and so the bridge, and the
    /// daemon's device pairing strings and pushes, which read the name
    /// from the file ([`load`]), never show an older name than the daemon
    /// does. Blocking.
    pub(crate) fn rename(&self, MachineName(name): MachineName) -> anyhow::Result<DaemonIdentity> {
        let mut current = self
            .current
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stored = Stored {
            id: current.id.clone(),
            name: Some(name.clone()),
        };
        let path = self.state_dir.join(FILE);
        staged(&self.state_dir, &stored)?
            .persist(&path)
            .with_context(|| format!("could not save the machine's name in {}", path.display()))?;
        // The file holds the name now, so this daemon goes by it too.
        *current = DaemonIdentity::new(stored.id, name);
        if let Err(error) = rho_atomic_file::sync_dir(&self.state_dir) {
            tracing::warn!(target: "rho_coding_agent::app::mesh::identity", %error, "could not sync the machine's new name to disk");
        }
        Ok(current.clone())
    }
}

/// `stored`, written and synced to a temporary file in `state_dir`, for
/// the caller to move into place.
fn staged(state_dir: &Path, stored: &Stored) -> io::Result<tempfile::NamedTempFile> {
    let mut staged = tempfile::NamedTempFile::new_in(state_dir)?;
    serde_json::to_writer_pretty(&mut staged, stored)?;
    staged.as_file().sync_all()?;
    Ok(staged)
}

fn read(path: &Path) -> anyhow::Result<Option<Stored>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Writes a new identity to `path`, in `state_dir`, unless one is there by
/// then, whose stands.
fn create(state_dir: &Path, path: &Path) -> io::Result<()> {
    let new = Stored {
        id: DaemonId::new(uuid::Uuid::new_v4().to_string()).expect("a UUID is a daemon id"),
        name: None,
    };
    match staged(state_dir, &new)?.persist_noclobber(path) {
        Ok(_) => rho_atomic_file::sync_dir(state_dir),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.error),
    }
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod tests;
