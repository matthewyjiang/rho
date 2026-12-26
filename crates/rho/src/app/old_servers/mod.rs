//! The bridge (`rho daemon serve --http`) and the MCP server (`rho mcp serve
//! --http`) that run as services of their own, as people set them up before
//! the daemon could listen itself.
//!
//! Each server leaves a note of what it serves while it runs ([`note`]). The
//! daemon asks the service manager about the services the docs name
//! ([`find`]), and tells whether it could serve each one's address in its
//! place ([`check`]). It does so for each it can, one after the other, once
//! it runs in rho's own service ([`takeover`]). `rho/daemon/status` lists what
//! became of each, and why the ones it could not are left.
//!
//! NEXT_MAJOR(cli): remove this with the commands that serve on their own.

mod check;
mod find;
mod looks;
mod note;
mod serving;
pub(crate) mod status_text;
mod takeover;

use std::{
    future::Future,
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use rho_protocol::{OldService, OldServiceState, OldServices};
use rho_providers::credentials::CredentialStoreBackend;
use tokio::time::Instant;

use self::{
    check::{check, Machine},
    find::find,
    looks::{Files, Looks},
    takeover::{BrokenOff, Mover},
};
pub(super) use self::{
    note::Note,
    serving::{still_serving, under_way, StillServing},
    takeover::{count_start, decline, settle_closed, Ready},
};
use crate::{
    app::{
        daemon_http::setup_proxy_url,
        daemon_listen::{record, NetworkHandle},
    },
    daemon::{
        self,
        own_service::OwnService,
        replaced_services::{self, Held, ReplacedServices, Stage},
        ConnectAs, DaemonPaths, Executable, DAEMON_RESTART_TIMEOUT,
    },
    daemon_service,
};

/// How often the daemon looks whether anything changed, first this long after
/// it started: a server an update replaced has moved to the new rho by then.
//
// Such a look reads a few files' times.
pub(super) const LOOK_EVERY: Duration = Duration::from_secs(60);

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
    /// What became of each.
    services: Vec<OldService>,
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
        let Found { services, seen } = found.as_ref()?;
        let all_seen = services.iter().all(|service| seen.contains(service));
        Some(OldServices::new(services.clone(), all_seen))
    }

    /// Notes that a person was shown `shown`. Blocking.
    pub(super) fn mark_seen(&self, shown: &[OldService]) -> anyhow::Result<()> {
        let Some(now) = self.found().as_ref().map(|found| found.services.clone()) else {
            return Ok(());
        };
        let mut seen = Vec::new();
        OwnService::of(&self.paths)?.note_replaced(|replaced| {
            replaced.mark_seen(&now, shown);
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

    /// One look, which asks the service managers only where it has to, and
    /// keeps [`Self::status`] true. Returns the servers whose place the daemon
    /// can take, each time it asked.
    pub(super) async fn look(&self, watch: &mut Watch) -> Vec<Ready> {
        self.try_look(watch).await.unwrap_or_else(|error| {
            tracing::warn!(error = %format!("{error:#}"), "could not look for older rho servers");
            Vec::new()
        })
    }

    async fn try_look(&self, watch: &mut Watch) -> anyhow::Result<Vec<Ready>> {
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
        let Some(files) = files else {
            return Ok(Vec::new());
        };
        let now = Instant::now();
        if !watch.looks.must_ask(&files, now) {
            return Ok(Vec::new());
        }
        let (asked, seen) = match self.ask(&watch.own_store).await {
            Ok((asked, seen)) => (Ok(asked), seen),
            Err(error) => (Err(format!("{error:#}")), Vec::new()),
        };
        Ok(match watch.looks.found(files, now, asked) {
            None => Vec::new(),
            Some(Ok(Asked { services, ready })) => {
                let services = services.clone();
                *self.found() = Some(Found { services, seen });
                ready.clone()
            }
            Some(Err(error)) => {
                tracing::warn!(%error, "could not check the older rho servers");
                *self.found() = None;
                Vec::new()
            }
        })
    }

    /// What became of every old service, which of them the daemon can take the
    /// place of now, and what a person saw of them last.
    async fn ask(&self, own_store: &OwnStore) -> anyhow::Result<(Asked, Vec<OldService>)> {
        let (paths, own_store) = (self.paths.clone(), Arc::clone(own_store));
        let (checked, replaced) =
            tokio::task::spawn_blocking(move || checked_now(&paths, &own_store)).await??;
        let mut asked = Asked::default();
        for (server, reason) in checked {
            let (reason, ready) = match reason {
                Ok(ready) => match blocked(ready.listen.address).await? {
                    None => (None, Some(ready)),
                    Some(reason) => (Some(reason), None),
                },
                Err(reason) => (Some(reason), None),
            };
            asked.ready.extend(ready);
            asked.services.extend(reason.map(|reason| {
                let state = OldServiceState::left(reason.to_string());
                OldService::new(server.name, server.address.to_string(), state)
            }));
        }
        add_moved(&mut asked.services, &replaced);
        Ok((asked, replaced.seen))
    }

    /// Takes the place of `ready` ([`Mover::take`]). The status says so at
    /// once where that worked, and why not after the next looks.
    pub(super) async fn take(&self, ready: Ready, watch: &Watch, network: &NetworkHandle) {
        let service = ready.service.clone();
        let taken = async {
            let mover = Mover::new(&self.paths, network)?;
            mover.take(ready, Arc::clone(&watch.own_store)).await
        };
        if let Err(error) = taken.await {
            let error = format!("{error:#}");
            tracing::warn!(%service, %error, "could not take the place of an older rho service yet");
        }
        self.show_moved().await;
    }

    /// Finishes what an earlier daemon began ([`Mover::resume`]).
    pub(super) async fn resume(&self, network: &NetworkHandle) {
        let resumed = async { Mover::new(&self.paths, network)?.resume().await };
        if let Err(error) = resumed.await {
            let error = format!("{error:#}");
            tracing::warn!(%error, "could not finish taking the place of an older rho service yet");
        }
        self.show_moved().await;
    }

    async fn show_moved(&self) {
        let paths = self.paths.clone();
        let read = tokio::task::spawn_blocking(move || replaced_services::read(&paths)).await;
        if let (Ok(Ok(replaced)), Some(found)) = (read, self.found().as_mut()) {
            add_moved(&mut found.services, &replaced);
        }
    }

    /// Has the old services start again by themselves, as an older rho waits
    /// to run in the daemon's place ([`takeover::prepare_older`]). Whether
    /// that worked.
    pub(super) async fn prepare_older(&self) -> bool {
        let paths = self.paths.clone();
        let prepared = tokio::task::spawn_blocking(move || takeover::prepare_older(&paths)).await;
        match prepared.map_err(anyhow::Error::from).flatten() {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "could not bring the older rho services back");
                false
            }
        }
    }
}

/// As the daemon restarts onto `next` and listens no more: has the services it
/// took the place of serve again where that is an older rho, which may not.
pub(super) async fn leave_to_older(paths: &DaemonPaths, next: &Executable) {
    let blocking = |work: fn(&DaemonPaths) -> anyhow::Result<bool>| {
        let paths = paths.clone();
        async move { tokio::task::spawn_blocking(move || work(&paths)).await? }
    };
    let left = async {
        // Runs the next rho only where that matters.
        let any = |paths: &DaemonPaths| Ok(!replaced_services::read(paths)?.moves.is_empty());
        if !blocking(any).await? {
            return Ok(());
        }
        let version = next.probe().await?;
        if crate::update::version_is_newer(env!("CARGO_PKG_VERSION"), &version) {
            blocking(|paths| takeover::leave_to_older(paths).map(|()| true)).await?;
        }
        anyhow::Ok(())
    };
    if let Err(error) = left.await {
        tracing::warn!(error = %format!("{error:#}"), "could not have the older rho services serve again");
    }
}

/// An old service that nobody moves while a command changes or removes it. It
/// must drop before that command asks the daemon to pair or to turn its
/// service on or off: those wait for the same lock.
pub(super) struct Unmoved {
    paths: DaemonPaths,
    unit: String,
    broken_off: Option<BrokenOff>,
    _held: Held,
}

impl Unmoved {
    /// Breaks off an unfinished move of the service `unit`.
    pub(super) async fn of(paths: &DaemonPaths, unit: &str) -> anyhow::Result<Self> {
        let mut unmoved = {
            let (paths, unit) = (paths.clone(), unit.to_owned());
            tokio::task::spawn_blocking(move || {
                let (held, broken_off) = takeover::break_off(&paths, &unit)?;
                anyhow::Ok(Self {
                    paths,
                    unit,
                    broken_off,
                    _held: held,
                })
            })
            .await??
        };
        if unmoved.broken_off.is_none() {
            return Ok(unmoved);
        }
        // A daemon may still listen there, or try to.
        if let Err(error) = unmoved.apply().await {
            let error = format!("{error:#}");
            tracing::warn!(service = unit, %error, "could not have the daemon give up an older rho service's address");
        }
        Ok(tokio::task::spawn_blocking(move || {
            if let Some(Err(error)) = unmoved.broken_off.as_mut().map(BrokenOff::start) {
                tracing::warn!(service = %unmoved.unit, %error, "could not have an older rho service serve again");
            }
            unmoved
        })
        .await?)
    }

    /// Has a daemon that runs follow its listen record.
    async fn apply(&self) -> anyhow::Result<()> {
        while_unmoved(async {
            if let Ok(connection) = daemon::connect(&self.paths, ConnectAs::Frontend.hello()).await
            {
                crate::app::daemon_http::setup_daemon::apply(&connection.client).await?;
            }
            Ok(())
        })
        .await
    }

    /// Leaves the address served as it was, as the caller could not change the
    /// service.
    pub(super) async fn put_back(mut self) {
        let Some(broken_off) = self.broken_off.take() else {
            return;
        };
        let paths = self.paths.clone();
        let put_back = async {
            let changed = tokio::task::spawn_blocking(move || broken_off.put_back(&paths));
            if changed.await?? {
                self.apply().await?;
            }
            anyhow::Ok(())
        };
        if let Err(error) = put_back.await {
            let error = format!("{error:#}");
            tracing::warn!(service = %self.unit, %error, "could not have rho serve an older service's address again");
        }
    }

    /// Forgets what rho did about the service, which its caller changed or
    /// removed. One that moved stays known where rho serves its address,
    /// `still_at`, for the way back to an older rho. Blocking.
    pub(super) fn changed(self, still_at: Option<SocketAddr>) -> anyhow::Result<()> {
        let known = |there: &replaced_services::Move| there.service == self.unit;
        if replaced_services::read(&self.paths)?
            .moves
            .iter()
            .any(known)
        {
            OwnService::of(&self.paths)?
                .note_replaced(|replaced| replaced.forget_unless_moved_to(&self.unit, still_at))?;
        }
        Ok(())
    }
}

/// What `asks` a daemon while an [`Unmoved`] is there. A daemon that restarts
/// onto an older rho waits for that to drop, so this gives up on one.
pub(super) async fn while_unmoved<T>(
    asks: impl Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    tokio::time::timeout(DAEMON_RESTART_TIMEOUT, asks)
        .await
        .unwrap_or_else(|_| {
            Err(anyhow::anyhow!(
                "the rho daemon did not answer within DAEMON_RESTART_TIMEOUT ({DAEMON_RESTART_TIMEOUT:?}); try again"
            ))
        })
}

/// What the looks know between them.
pub(super) struct Watch {
    own_store: OwnStore,
    looks: Looks<Result<Asked, String>>,
}

impl Watch {
    /// `own_store` reads the credential store the daemon uses.
    pub(super) fn new(
        own_store: impl Fn() -> CredentialStoreBackend + Send + Sync + 'static,
    ) -> Self {
        Self {
            own_store: Arc::new(own_store),
            looks: Looks::default(),
        }
    }
}

/// What a look that asked found.
#[derive(Default, PartialEq, Eq)]
struct Asked {
    services: Vec<OldService>,
    ready: Vec<Ready>,
}

/// Lists the services rho took the place of among `services`, which has those
/// it left.
fn add_moved(services: &mut Vec<OldService>, replaced: &ReplacedServices) {
    for there in &replaced.moves {
        if there.stage == Stage::Moved {
            services.retain(|service| service.name != there.service);
            services.push(OldService::new(
                there.service.clone(),
                there.address.to_string(),
                OldServiceState::Moved,
            ));
        }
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

type Checked = Vec<(check::OldServer, Result<Ready, check::Reason>)>;

/// Every old server that runs now, as the daemon could take its place or with
/// why it can't, and what rho did about them so far. Blocking.
fn checked_now(
    paths: &DaemonPaths,
    own_store: &OwnStore,
) -> anyhow::Result<(Checked, ReplacedServices)> {
    let service = OwnService::of(paths)?;
    let mut servers = find(paths, &service)?;
    let replaced = replaced_services::read(paths)?;
    // One whose move goes on is settled once that is.
    servers.retain(|server| {
        let mut unsettled = replaced.unsettled();
        !unsettled.any(|there| there.service == server.name)
    });
    if servers.is_empty() {
        return Ok((Vec::new(), replaced));
    }
    let machine = Machine {
        record: record::read(&paths.state_dir)?,
        own_store: own_store(),
        lingers: service.runs_on_after_logout()?,
        standing: service.standing()?,
        other_unit: daemon_service::other_unit(paths),
        replaced,
    };
    let mut checked = Vec::new();
    for (server, ready) in servers.iter().zip(check(&servers, &machine)) {
        let ready = match ready {
            Ok(mut ready) => {
                if ready.listen.serves.bridge() {
                    ready.listen.url = setup_proxy_url(&service.old_service(&server.name))?;
                }
                Ok(ready)
            }
            Err(reason) => Err(reason),
        };
        checked.push(ready);
    }
    Ok((servers.into_iter().zip(checked).collect(), machine.replaced))
}

/// Why other machines would not reach `address` once this process listens
/// there, though they reach the old server. That is so only where the daemon
/// runs from a copy of its own, as a firewall rule names one program: any other
/// runs the file the server runs.
#[cfg(windows)]
async fn blocked(address: SocketAddr) -> anyhow::Result<Option<check::Reason>> {
    let running = daemon::started_path()?;
    let from_copy = crate::update::scoop_rho_of_copy(&running)?.is_some();
    let blocks = from_copy && crate::app::daemon_http::firewall_blocks_this_process(address).await;
    Ok(blocks.then_some(check::Reason::Firewall(running)))
}

#[cfg(not(windows))]
async fn blocked(_: SocketAddr) -> anyhow::Result<Option<check::Reason>> {
    Ok(None)
}
