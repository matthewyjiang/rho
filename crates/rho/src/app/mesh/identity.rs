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
/// by `host_name` unless a person named it. Concurrent first calls agree:
/// each writes a whole file aside and moves it in only where none exists,
/// then reads back whichever won. A file it cannot read is an error, never
/// replaced: a new id would orphan every machine that knows the old one.
pub(crate) fn load_or_create(
    state_dir: &Path,
    host_name: impl FnOnce() -> String,
) -> anyhow::Result<DaemonIdentity> {
    let path = state_dir.join(FILE);
    let stored = match read(&path)? {
        Some(stored) => stored,
        None => create(state_dir, &path)?,
    };
    let name = stored.name.unwrap_or_else(host_name);
    Ok(DaemonIdentity::new(stored.id, name))
}

fn read(path: &Path) -> anyhow::Result<Option<Stored>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .with_context(|| format!("could not read the daemon's identity in {}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error)
            .with_context(|| format!("could not read the daemon's identity in {}", path.display())),
    }
}

/// Writes a new identity to `path` unless one is there by then, and returns
/// the one there.
fn create(state_dir: &Path, path: &Path) -> anyhow::Result<Stored> {
    let new = Stored {
        id: DaemonId::new(uuid::Uuid::new_v4().to_string())?,
        name: None,
    };
    let write = || -> io::Result<()> {
        let mut staged = tempfile::NamedTempFile::new_in(state_dir)?;
        serde_json::to_writer_pretty(&mut staged, &new)?;
        staged.as_file().sync_all()?;
        match staged.persist_noclobber(path) {
            Ok(_) => Ok(()),
            // Another start made it first: theirs stands.
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.error),
        }
    };
    write()
        .with_context(|| format!("could not save the daemon's identity in {}", path.display()))?;
    read(path)?.with_context(|| format!("the daemon's identity in {} vanished", path.display()))
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod tests;
