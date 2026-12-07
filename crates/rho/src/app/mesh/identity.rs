//! The daemon's identity: a [`DaemonId`] made once per rho home, and the
//! name its machine goes by. Both live in `<rho home>/daemon/identity.json`,
//! so the id outlives restarts, upgrades and host renames, and other
//! machines can keep naming this one by it.

use std::{fs, io, path::Path};

use anyhow::Context;
use rho_protocol::{DaemonId, DaemonIdentity};
use serde::{Deserialize, Serialize};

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
    let mut staged = tempfile::NamedTempFile::new_in(state_dir)?;
    serde_json::to_writer_pretty(&mut staged, &new)?;
    staged.as_file().sync_all()?;
    match staged.persist_noclobber(path) {
        Ok(_) => crate::daemon::sync_dir(state_dir),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.error),
    }
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod tests;
