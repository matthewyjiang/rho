//! The bridge (`rho daemon serve --http`) and the MCP server (`rho mcp serve
//! --http`) that run as services of their own, as people set them up before
//! the daemon could listen itself.
//!
//! Each server leaves a note of what it serves while it runs ([`note`]). The
//! daemon asks the service manager about the services the docs name
//! ([`find`]), and tells whether it could serve each one's address in its
//! place ([`check`]). `rho/daemon/status` lists the ones it could not, and
//! why.
//!
//! NEXT_MAJOR(cli): remove this with the commands that serve on their own.

mod check;
mod find;
mod looks;
mod note;
pub(crate) mod status_text;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use rho_protocol::{OldService, OldServiceState, OldServices};
use rho_providers::credentials::CredentialStoreBackend;
use tokio::time::Instant;

pub(super) use self::note::Note;
use self::{
    check::{check, Machine},
    find::find,
    looks::{Files, Looks},
};
use crate::{
    app::daemon_listen::record,
    daemon::{own_service::OwnService, replaced_services, DaemonPaths},
    daemon_service,
};

/// How often the daemon looks whether anything changed, first this long after
/// it started: a server an update replaced has moved to the new rho by then.
//
// Such a look reads a few files' times.
const LOOK_EVERY: Duration = Duration::from_secs(60);

/// The daemon's own credential store now, read from its config. Blocking.
type OwnStore = Arc<dyn Fn() -> CredentialStoreBackend + Send + Sync>;

/// What the daemon knows of the old servers beside it.
pub(super) struct OldServers {
    paths: DaemonPaths,
    /// `None` until the first look settled, and on a machine or a rho home
    /// that cannot have rho's service, which could not take a server's place.
    found: Mutex<Option<Found>>,
}

struct Found {
    left: Vec<OldService>,
    /// What a person was shown last.
    seen: Vec<OldService>,
}

impl OldServers {
    pub(super) fn new(paths: DaemonPaths) -> Self {
        Self {
            paths,
            found: Mutex::default(),
        }
    }

    /// The old servers for `rho/daemon/status`.
    pub(super) fn status(&self) -> Option<OldServices> {
        let found = self.found();
        let Found { left, seen } = found.as_ref()?;
        let all_seen = left.iter().all(|service| seen.contains(service));
        Some(OldServices::new(left.clone(), all_seen))
    }

    /// Notes that a person was shown `shown`. Blocking.
    pub(super) fn mark_seen(&self, shown: &[OldService]) -> anyhow::Result<()> {
        let Some(left) = self.found().as_ref().map(|found| found.left.clone()) else {
            return Ok(());
        };
        let mut seen = Vec::new();
        OwnService::of(&self.paths)?.note_replaced(|replaced| {
            replaced.mark_seen(&left, shown);
            seen.clone_from(&replaced.seen);
        })?;
        if let Some(found) = self.found().as_mut() {
            found.seen = seen;
        }
        Ok(())
    }

    fn found(&self) -> MutexGuard<'_, Option<Found>> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps [`Self::status`] true for as long as the daemon runs. `own_store`
    /// reads the credential store the daemon uses.
    pub(super) async fn watch(
        self: Arc<Self>,
        own_store: impl Fn() -> CredentialStoreBackend + Send + Sync + 'static,
    ) {
        let own_store: OwnStore = Arc::new(own_store);
        let mut looks = Looks::default();
        loop {
            tokio::time::sleep(LOOK_EVERY).await;
            if let Err(error) = self.look(&own_store, &mut looks).await {
                tracing::warn!(error = %format!("{error:#}"), "could not look for older rho servers");
            }
        }
    }

    /// One look, which asks the service managers only where it has to.
    async fn look(
        &self,
        own_store: &OwnStore,
        looks: &mut Looks<Result<Vec<OldService>, String>>,
    ) -> anyhow::Result<()> {
        let paths = self.paths.clone();
        let files = tokio::task::spawn_blocking(move || {
            // Also where nothing could take a server's place: each may hold
            // secrets.
            note::sweep(&paths.state_dir);
            OwnService::of(&paths)
                .ok()
                .map(|service| files(&paths, &service))
        })
        .await?;
        let Some(files) = files else { return Ok(()) };
        let now = Instant::now();
        if !looks.must_ask(&files, now) {
            return Ok(());
        }
        let (left, seen) = match self.ask(own_store).await {
            Ok((left, seen)) => (Ok(left), seen),
            Err(error) => (Err(format!("{error:#}")), Vec::new()),
        };
        match looks.found(files, now, left) {
            None => {}
            Some(Ok(left)) => {
                let left = left.clone();
                *self.found() = Some(Found { left, seen });
            }
            Some(Err(error)) => {
                tracing::warn!(%error, "could not check the older rho servers");
                *self.found() = None;
            }
        }
        Ok(())
    }

    /// The old servers the daemon could not take the place of now, and what a
    /// person saw of them last.
    async fn ask(
        &self,
        own_store: &OwnStore,
    ) -> anyhow::Result<(Vec<OldService>, Vec<OldService>)> {
        let (paths, own_store) = (self.paths.clone(), Arc::clone(own_store));
        let (checked, seen) =
            tokio::task::spawn_blocking(move || checked_now(&paths, &own_store)).await??;
        #[cfg(windows)]
        let checked = left_by_firewall(checked).await?;
        let left = checked.into_iter().filter_map(|(server, reason)| {
            let state = OldServiceState::left(reason?.to_string());
            Some(OldService::new(
                server.name,
                server.address.to_string(),
                state,
            ))
        });
        Ok((left.collect(), seen))
    }
}

/// The files as they are now. Blocking.
fn files(paths: &DaemonPaths, service: &OwnService) -> Files {
    let notes = note::dir(&paths.state_dir);
    let mut files: Vec<PathBuf> = std::fs::read_dir(notes)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files.push(record::path(&paths.state_dir));
    files.push(replaced_services::path(paths));
    for service in service.old_services().iter().chain([&service.files()]) {
        files.extend(service.paths().map(PathBuf::from));
    }
    files
        .into_iter()
        .map(|path| {
            let changed = std::fs::symlink_metadata(&path).and_then(|file| file.modified());
            (path, changed.ok())
        })
        .collect()
}

type Checked = Vec<(check::OldServer, Option<check::Reason>)>;

/// Every old server that runs now, with why it is left, and what a person saw
/// of them last. Blocking.
fn checked_now(
    paths: &DaemonPaths,
    own_store: &OwnStore,
) -> anyhow::Result<(Checked, Vec<OldService>)> {
    let service = OwnService::of(paths)?;
    let servers = find(paths, &service)?;
    if servers.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let machine = Machine {
        record: record::read(&paths.state_dir)?,
        own_store: own_store(),
        lingers: service.runs_on_after_logout()?,
        standing: service.standing()?,
        other_unit: daemon_service::other_unit(paths),
    };
    let reasons = check(&servers, &machine);
    let seen = replaced_services::read(paths)?.seen;
    Ok((servers.into_iter().zip(reasons).collect(), seen))
}

/// `checked`, leaving each server whose address other machines would no
/// longer reach once this process listens there. That is so only where the
/// daemon runs from a copy of its own, as a firewall rule names one program:
/// any other runs the file the server runs.
#[cfg(windows)]
async fn left_by_firewall(mut checked: Checked) -> anyhow::Result<Checked> {
    let running = crate::daemon::started_path()?;
    if crate::update::scoop_rho_of_copy(&running)?.is_none() {
        return Ok(checked);
    }
    for (server, reason) in &mut checked {
        if reason.is_none()
            && crate::app::daemon_http::firewall_blocks_this_process(server.address).await
        {
            *reason = Some(check::Reason::Firewall(running.clone()));
        }
    }
    Ok(checked)
}
