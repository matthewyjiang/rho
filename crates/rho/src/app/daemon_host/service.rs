//! rho's own service as the daemon sees it: whether it is on, turning it on
//! and off for a client, and moving the daemon into it.
//!
//! A daemon a client started, before the service was on say, makes way for
//! the service's process once nothing would be cut short. That process
//! already waits for the daemon's lock by then, so rho is never without one
//! of the two.

mod listening;
mod old_services;
mod pairing_wait;

use std::{path::PathBuf, sync::Arc, time::Duration};

use rho_protocol::{
    Caller, DaemonServiceOffParams, DaemonServiceOnParams, DaemonServiceOnResponse,
    DaemonServiceSeenParams, DaemonServiceSeenResponse, DaemonStatusAnswer, ErrorCode, RpcError,
    ServiceStatus, DAEMON_SERVICE_OFF, DAEMON_SERVICE_ON, DAEMON_SERVICE_SEEN,
};
use tokio::{sync::Mutex, time::Instant};

use super::{
    machine::{blocking, failed, log_call},
    machine_update::Follow,
    DaemonHost,
};
use crate::{
    app::{
        daemon_listen::NetworkHandle,
        old_servers::{self, OldServers},
    },
    daemon::{
        own_service::{self, Daemon},
        DaemonPaths,
    },
    daemon_service::{self, KeptRunning},
};

pub(super) use self::{listening::Listening, pairing_wait::PairingWait};

/// How long `rho/daemon/status` repeats what it found: on macOS and Windows
/// it runs a program to find it, and `rho update` asks 20 times a second, so
/// one in 100 of those asks runs it.
const STATUS_AGE: Duration = Duration::from_secs(5);

/// How often a daemon outside the service that is on has the manager start
/// the service's process, should it not wait yet. Each ask is one request of
/// under 10 ms, and only a process that failed needs a second.
const START_SUCCESSOR_EVERY: Duration = Duration::from_secs(60);

/// The daemon's hold on rho's own service.
pub(in crate::app) struct HostedService {
    paths: DaemonPaths,
    status: Mutex<Option<(Instant, ServiceStatus)>>,
    old_servers: Arc<OldServers>,
    pub(super) pairing: Arc<PairingWait>,
}

impl HostedService {
    pub(in crate::app) fn new(paths: DaemonPaths) -> Arc<Self> {
        Arc::new(Self {
            old_servers: Arc::new(OldServers::new(paths.clone())),
            paths,
            status: Mutex::default(),
            pairing: Arc::default(),
        })
    }

    /// The servers that rho's own service could take the place of.
    pub(in crate::app) fn old_servers(&self) -> &Arc<OldServers> {
        &self.old_servers
    }

    /// Adds what `rho/daemon/status` says of the services.
    pub(super) async fn describe(&self, answer: &mut DaemonStatusAnswer) {
        answer.service = self.status().await;
        answer.old_services = self.old_servers.status();
    }

    async fn status(&self) -> Option<ServiceStatus> {
        let mut status = self.status.lock().await;
        if let Some((found, status)) = &*status {
            if found.elapsed() < STATUS_AGE {
                return Some(status.clone());
            }
        }
        let paths = self.paths.clone();
        let found = blocking(move || daemon_service::status(&paths))
            .await
            .ok()?;
        *status = Some((Instant::now(), found.clone()));
        Some(found)
    }

    pub(super) async fn turn_on(
        &self,
        caller: &Caller,
        _: DaemonServiceOnParams,
    ) -> Result<DaemonServiceOnResponse, RpcError> {
        log_call(caller, DAEMON_SERVICE_ON, []);
        self.change(daemon_service::turn_on)
            .await
            .map(DaemonServiceOnResponse::new)
    }

    pub(super) async fn turn_off(
        &self,
        caller: &Caller,
        _: DaemonServiceOffParams,
    ) -> Result<(), RpcError> {
        log_call(caller, DAEMON_SERVICE_OFF, []);
        self.change(old_servers::decline).await
    }

    /// Has the service keep rho running, as `daemon_service::keep_running`
    /// says.
    pub(super) async fn keep_running(&self) -> KeptRunning {
        self.change(|paths, daemon| Ok(daemon_service::keep_running(paths, daemon)))
            .await
            .unwrap_or(KeptRunning::Impossible)
    }

    /// Has the service be as it was before [`Self::keep_running`], which
    /// returned `kept`.
    pub(super) async fn undo_keep_running(&self, kept: KeptRunning) {
        if let Some(undo) = kept.undo() {
            // Its failure is logged.
            let _ = self.change(undo).await;
        }
    }

    pub(super) async fn seen(
        &self,
        caller: &Caller,
        params: DaemonServiceSeenParams,
    ) -> Result<DaemonServiceSeenResponse, RpcError> {
        log_call(caller, DAEMON_SERVICE_SEEN, []);
        let old_servers = Arc::clone(&self.old_servers);
        blocking(move || old_servers.mark_seen(&params.services))
            .await?
            .map_err(|error| failed(format!("{error:#}")))?;
        Ok(DaemonServiceSeenResponse::default())
    }

    /// Has the service run the rho an update put at `landed` instead of this
    /// one, and returns the path that rho is run by. The daemon runs it all
    /// the same where the service could not be changed.
    pub(super) async fn follow(&self, landed: PathBuf) -> PathBuf {
        let landed = daemon_service::kept_path(landed);
        let (paths, program) = (self.paths.clone(), landed.clone());
        let followed = blocking(move || daemon_service::follow(&paths, &program)).await;
        if let Ok(Err(error)) = followed {
            let error = format!("{error:#}");
            tracing::warn!(%error, "could not have the rho service run the updated rho");
        }
        landed
    }

    async fn change<T: Send + 'static>(
        &self,
        change: fn(&DaemonPaths, Daemon) -> anyhow::Result<T>,
    ) -> Result<T, RpcError> {
        // Held meanwhile, so no status keeps what this changes.
        let mut status = self.status.lock().await;
        *status = None;
        let paths = self.paths.clone();
        let daemon = Daemon::of_this_process();
        blocking(move || change(&paths, daemon))
            .await?
            .map_err(|error| {
                let why = format!("{error:#}");
                tracing::warn!(%why, "could not change the rho service");
                RpcError::new(ErrorCode::HostCallFailed, why)
            })
    }
}

/// What a daemon outside the service knows between its checks.
#[derive(Default)]
pub(super) struct MovingIn {
    /// When the manager was last asked to start the service's process, or
    /// that process turned out to run another rho.
    asked: Option<Instant>,
    /// The process that waits runs another rho, as last seen.
    waits_for_another: bool,
}

impl MovingIn {
    /// Whether the service's process waits for this daemon to end, having
    /// it started where the service is on. Once it waits, a daemon that is
    /// not `idle` asks no manager about it.
    async fn successor_waits(&mut self, service: &HostedService, idle: bool) -> bool {
        if own_service::in_service() {
            return false;
        }
        let waits = own_service::successor_waits(&service.paths);
        let ask = self
            .asked
            .is_none_or(|asked| asked.elapsed() >= START_SUCCESSOR_EVERY);
        let due = if waits {
            idle && (!self.waits_for_another || ask)
        } else {
            ask
        };
        if !due {
            return false;
        }
        if !waits {
            self.asked = Some(Instant::now());
        }
        let paths = service.paths.clone();
        let ours = blocking(move || {
            let Some(service) = daemon_service::running_this_rho(&paths) else {
                return false;
            };
            if !waits {
                if let Err(error) = service.start() {
                    tracing::warn!(%error, "could not start the rho service; trying again");
                }
            }
            true
        })
        .await
        .unwrap_or(false);
        self.waits_for_another = waits && !ours;
        if self.waits_for_another {
            self.asked = Some(Instant::now());
        }
        // Just started, it may not wait yet; the next check sees it.
        waits && ours
    }
}

impl DaemonHost {
    /// The host, which answers for `service` and for where the daemon
    /// listens, which is on `network`.
    pub(in crate::app) fn with_listening(
        mut self,
        network: NetworkHandle,
        service: Arc<HostedService>,
    ) -> Self {
        self.machine.listen_with(Arc::new(Listening::new(
            network.clone(),
            Arc::clone(&service),
        )));
        self.machine.mcp_status.network = Some(network.clone());
        self.network = Some(network);
        self.service = Some(service);
        self
    }

    /// Makes way for the service's process, once it waits and nothing would
    /// be cut short. Whether the daemon ends for it.
    pub(super) async fn move_into_service(&self, moving: &mut MovingIn) -> bool {
        let Some(service) = &self.service else {
            return false;
        };
        let idle = self.work.in_progress() == 0 && service.pairing.is_over();
        let waits = moving.successor_waits(service, idle).await;
        if !waits || !service.pairing.is_over() {
            return false;
        }
        // Not while an update of rho runs or waits to be settled, which the
        // daemon's end would cut short. Nor while a session lives in memory
        // alone, also one no client follows just now: unlike an update, this
        // promises to interrupt nothing.
        let updates = self.machine.updates();
        let sessions = &self.work.sessions;
        if !updates.commit(Follow::Watch, || {
            !sessions.any_unsaved() && self.claim_idle()
        }) {
            return false;
        }
        tracing::info!("making way for the rho service");
        self.begin_replace();
        true
    }
}
