//! What rho knows of the services its own takes the place of: a bridge and
//! an MCP server with a service each ([`super::service`]). It is a private
//! file, `moves.json`, which changes only while rho's own service is locked
//! ([`super::own_service::OwnService::note_replaced`]). Beside it is a copy of
//! the file of each service that rho took the place of, which brings the
//! service back when rho is to be older again.
//!
//! Whoever moves a service, or changes one that may be moved meanwhile, holds
//! [`hold`]'s lock throughout.

use std::{fs, io, net::SocketAddr, path::PathBuf};

use anyhow::Context as _;
use rho_protocol::OldService;
use serde::{Deserialize, Serialize};

use super::{lock, platform, service::ServiceFiles, DaemonPaths};

const FILE: &str = "moves.json";
const LOCK: &str = "moves.lock";

/// The version of the file this rho reads and writes.
const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ReplacedServices {
    /// A person turned rho's service off, so rho moves none into it.
    pub(crate) declined: bool,
    /// What the person was shown of them last.
    pub(crate) seen: Vec<OldService>,
    /// The services rho takes the place of, or tried to, each once.
    pub(crate) moves: Vec<Move>,
}

/// One old service that rho takes the place of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Move {
    /// [`ServiceFiles::unit`].
    pub(crate) service: String,
    pub(crate) address: SocketAddr,
    #[serde(flatten)]
    pub(crate) stage: Stage,
}

/// How far a [`Move`] is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub(crate) enum Stage {
    /// Both the service, which stays installed and enabled, and rho's listen
    /// record have the address, so whichever starts serves it.
    Both {
        /// How often rho started since without finishing the move.
        starts: u32,
        /// It had moved already, and its service is back only as an older rho
        /// is to run.
        #[serde(default)]
        had_moved: bool,
    },
    /// Rho serves the address, and the service's file is gone.
    Moved,
    /// It had moved, and a person turned rho's service off since. Its service,
    /// back for an older rho, is still to be removed, and never to start.
    Closed,
    /// Rho could not, and the service serves the address as it did.
    Failed {
        /// Why, as a person reads it.
        reason: String,
        /// The rho that tried. Only another tries again.
        version: String,
    },
}

impl Stage {
    pub(crate) fn failed(reason: String) -> Self {
        Self::Failed {
            reason,
            version: env!("CARGO_PKG_VERSION").to_owned(),
        }
    }
}

impl ReplacedServices {
    /// Has `service`'s move be at `stage`, in place of what there was of it.
    pub(crate) fn set(&mut self, service: &str, address: SocketAddr, stage: Stage) {
        self.forget(service);
        self.moves.push(Move {
            service: service.to_owned(),
            address,
            stage,
        });
    }

    /// Forgets what rho did about `service`.
    pub(crate) fn forget(&mut self, service: &str) {
        self.moves.retain(|there| there.service != service);
    }

    /// [`Self::forget`], unless `service` moved and rho still serves its
    /// address, `still_at`.
    pub(crate) fn forget_unless_moved_to(&mut self, service: &str, still_at: Option<SocketAddr>) {
        self.moves.retain(|there| {
            there.service != service
                || (there.stage == Stage::Moved && still_at == Some(there.address))
        });
    }

    /// The moves begun and not finished.
    pub(crate) fn unfinished(&self) -> impl Iterator<Item = &Move> {
        self.moves
            .iter()
            .filter(|there| matches!(there.stage, Stage::Both { .. }))
    }

    /// Has the services that are back though they had moved be removed.
    pub(crate) fn close_moved(&mut self) {
        for there in &mut self.moves {
            if let Stage::Both {
                had_moved: true, ..
            } = there.stage
            {
                there.stage = Stage::Closed;
            }
        }
    }

    /// The moves that rho has something left to do about.
    pub(crate) fn unsettled(&self) -> impl Iterator<Item = &Move> {
        self.moves
            .iter()
            .filter(|there| matches!(there.stage, Stage::Both { .. } | Stage::Closed))
    }

    /// Why this rho could not take `service`'s place, if it tried.
    pub(crate) fn failure(&self, service: &str) -> Option<&str> {
        self.moves.iter().find_map(|there| match &there.stage {
            Stage::Failed { reason, version }
                if there.service == service && version == env!("CARGO_PKG_VERSION") =>
            {
                Some(reason.as_str())
            }
            _ => None,
        })
    }

    /// Counts this start of rho against each unfinished move, and returns
    /// those it must no longer try: a second start means that the first one
    /// after the move began ended before it was done, maybe because of it.
    pub(crate) fn count_start(&mut self) -> Vec<Move> {
        let mut given_up = Vec::new();
        for there in &mut self.moves {
            if let Stage::Both { starts, .. } = &mut there.stage {
                *starts += 1;
                if *starts > 1 {
                    given_up.push(there.clone());
                }
            }
        }
        given_up
    }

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
    prepare_dir(paths)?;
    let mut json = serde_json::to_vec_pretty(&Versioned {
        version: VERSION,
        replaced,
    })?;
    json.push(b'\n');
    let path = path(paths);
    crate::config_writer::write_bytes_atomically(&path, &json)
        .with_context(|| format!("could not save {}", path.display()))
}

/// Held while old services are moved or changed. Released as it drops, also
/// if this process dies.
#[derive(Debug)]
pub(crate) struct Held(fs::File);

impl Drop for Held {
    /// Closing the file would not do: a program being started just then has
    /// a copy of it until it runs.
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

/// Waits until nobody else moves or changes old services. Blocking.
pub(crate) fn hold(paths: &DaemonPaths) -> anyhow::Result<Held> {
    let (file, path) = lock_file(paths)?;
    fs2::FileExt::lock_exclusive(&file)
        .with_context(|| format!("could not lock {}", path.display()))?;
    Ok(Held(file))
}

/// [`hold`], or `None` at once while somebody else does.
pub(crate) fn try_hold(paths: &DaemonPaths) -> anyhow::Result<Option<Held>> {
    let (file, path) = lock_file(paths)?;
    match fs2::FileExt::try_lock_exclusive(&file) {
        Ok(()) => Ok(Some(Held(file))),
        Err(error) if lock::is_contended(&error) => Ok(None),
        Err(error) => Err(error).with_context(|| format!("could not lock {}", path.display())),
    }
}

fn lock_file(paths: &DaemonPaths) -> anyhow::Result<(fs::File, PathBuf)> {
    let path = prepare_dir(paths)?.join(LOCK);
    let file = platform::open_lock_file(&path)
        .with_context(|| format!("could not open {}", path.display()))?;
    Ok((file, path))
}

fn prepare_dir(paths: &DaemonPaths) -> anyhow::Result<PathBuf> {
    let dir = paths.replaced_services();
    super::create_private_dir(&dir)
        .with_context(|| format!("could not create {}", dir.display()))?;
    Ok(dir)
}

/// Keeps a copy of the file of `service`, which may hold secrets, for this
/// user alone. Blocking.
pub(crate) fn keep_copy(paths: &DaemonPaths, service: &ServiceFiles) -> anyhow::Result<()> {
    let copy = prepare_dir(paths)?.join(&service.unit);
    let definition = fs::read(&service.definition)
        .with_context(|| format!("could not read {}", service.definition.display()))?;
    crate::config_writer::write_bytes_atomically(&copy, &definition)
        .with_context(|| format!("could not save {}", copy.display()))
}

/// Puts the file of `service` back where it was, unless one is there.
/// Blocking.
pub(crate) fn restore(paths: &DaemonPaths, service: &ServiceFiles) -> anyhow::Result<()> {
    if service.definition.exists() {
        return Ok(());
    }
    let copy = paths.replaced_services().join(&service.unit);
    let definition =
        fs::read(&copy).with_context(|| format!("could not read {}", copy.display()))?;
    if let Some(dir) = service.definition.parent() {
        fs::create_dir_all(dir).with_context(|| format!("could not create {}", dir.display()))?;
    }
    crate::config_writer::write_bytes_atomically(&service.definition, &definition)
        .with_context(|| format!("could not save {}", service.definition.display()))
}

#[cfg(test)]
#[path = "replaced_services_tests.rs"]
mod tests;
