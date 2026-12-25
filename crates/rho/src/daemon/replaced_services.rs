//! What rho knows of the services its own takes the place of: a bridge and
//! an MCP server with a service each ([`super::service`]). It is a private
//! file, `moves.json`, which changes only while rho's own service is locked
//! ([`super::own_service::OwnService::note_replaced`]).

use std::{fs, io, path::PathBuf};

use anyhow::Context as _;
use rho_protocol::OldService;
use serde::{Deserialize, Serialize};

use super::DaemonPaths;

const FILE: &str = "moves.json";

/// The version of the file this rho reads and writes.
const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ReplacedServices {
    /// A person turned rho's service off, so rho moves none into it.
    pub(crate) declined: bool,
    /// What the person was shown of them last.
    pub(crate) seen: Vec<OldService>,
}

impl ReplacedServices {
    /// Notes that a person was shown `shown`. Of what they ever saw, only
    /// what is still among `now` stays, so this does not grow.
    pub(crate) fn mark_seen(&mut self, now: &[OldService], shown: &[OldService]) {
        let seen = |service: &&OldService| shown.contains(service) || self.seen.contains(service);
        self.seen = now.iter().filter(seen).cloned().collect();
    }
}

#[derive(Serialize, Deserialize)]
struct Versioned<T> {
    version: u32,
    #[serde(flatten)]
    replaced: T,
}

/// Where the file is.
pub(crate) fn path(paths: &DaemonPaths) -> PathBuf {
    paths.replaced_services().join(FILE)
}

/// What the file says; nothing where there is none. Blocking.
pub(crate) fn read(paths: &DaemonPaths) -> anyhow::Result<ReplacedServices> {
    #[derive(Deserialize)]
    struct Any {}
    let path = path(paths);
    let json = match fs::read(&path) {
        Ok(json) => json,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(ReplacedServices::default())
        }
        Err(error) => {
            return Err(error).with_context(|| format!("could not read {}", path.display()))
        }
    };
    let unread = || format!("could not read {}", path.display());
    // Read first, as another version may hold anything else.
    let Versioned { version, .. } =
        serde_json::from_slice::<Versioned<Any>>(&json).with_context(unread)?;
    anyhow::ensure!(
        version == VERSION,
        "{} is from another rho; update rho",
        path.display()
    );
    let Versioned { replaced, .. } = serde_json::from_slice(&json).with_context(unread)?;
    Ok(replaced)
}

pub(super) fn write(paths: &DaemonPaths, replaced: &ReplacedServices) -> anyhow::Result<()> {
    let dir = paths.replaced_services();
    super::create_private_dir(&dir)
        .with_context(|| format!("could not create {}", dir.display()))?;
    let mut json = serde_json::to_vec_pretty(&Versioned {
        version: VERSION,
        replaced,
    })?;
    json.push(b'\n');
    let path = path(paths);
    crate::config_writer::write_bytes_atomically(&path, &json)
        .with_context(|| format!("could not save {}", path.display()))
}

#[cfg(test)]
#[path = "replaced_services_tests.rs"]
mod tests;
