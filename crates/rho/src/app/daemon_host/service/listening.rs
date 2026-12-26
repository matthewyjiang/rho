//! Turning on the daemon's own listening for `rho/mesh/listen`
//! (`docs/mesh.md`), so that devices, linked machines and MCP clients reach
//! this machine: it adds this machine's Tailscale or NetBird address and
//! loopback to the listen record (`app::daemon_listen`), and turns on the
//! service that keeps rho running (`super::service`).
//!
//! It converges, so a client asks every time it links or pairs. A bridge that
//! an earlier setup gave a service of its own is kept instead
//! (`daemon_http::listen`). What a person must do first it refuses as a
//! [`ListenRefusal`], and leaves everything as it was.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::Arc,
};

use anyhow::Context as _;
use rho_protocol::{
    AfterLogout, Caller, DaemonNetworkApplyResponse, DaemonServiceOffParams,
    DaemonServiceOffResponse, DaemonServiceOnParams, DaemonServiceOnResponse, ErrorCode,
    ListenRefusal, MeshListenParams, MeshListenResponse, NetworkService, NetworkStatus, RpcError,
};
use rho_providers::credentials::CredentialStoreBackend;

use super::{
    super::{auth::off_workers, mcp_secrets::store_error},
    HostedService,
};
use crate::{
    app::{
        daemon_http::{
            firewall,
            listen::{self, ListenFailed},
            reached::{self, Reached},
            server::ws_url,
            setup::listen_port,
            setup_overlay::{find_overlay, Overlay},
        },
        daemon_listen::{
            changes::{self, opened, AskedFor, NotOpened, Undo, NOT_CHANGED},
            record::ListenRecord,
            NetworkHandle,
        },
        mcp_server::mcp_served_apart,
        old_servers,
    },
    credential_store,
    daemon::{
        replaced_services::{self, Held},
        DaemonPaths,
    },
    daemon_service::{self, KeptRunning},
};

/// The daemon's hold on where it listens and what keeps it running.
pub(in crate::app::daemon_host) struct Listening {
    paths: DaemonPaths,
    network: NetworkHandle,
    service: Arc<HostedService>,
    /// Held by each call that turns listening or the service on or off: a
    /// second one that turns listening on would find the first's new address
    /// on the port and call it taken, and one that changes the record would
    /// keep the first from undoing what it changed.
    turning: tokio::sync::Mutex<()>,
}

impl Listening {
    /// `listening`, or the answer of a daemon without it, as a test's.
    pub(in crate::app::daemon_host) fn required(
        listening: Option<&Arc<Self>>,
    ) -> Result<&Self, RpcError> {
        listening
            .map(Arc::as_ref)
            .ok_or_else(|| RpcError::new(ErrorCode::MethodNotFound, "this daemon listens nowhere"))
    }

    pub(in crate::app::daemon_host) fn new(
        network: NetworkHandle,
        service: Arc<HostedService>,
    ) -> Self {
        Self {
            paths: service.paths.clone(),
            network,
            service,
            turning: tokio::sync::Mutex::default(),
        }
    }

    pub(in crate::app::daemon_host) fn service(&self) -> &HostedService {
        &self.service
    }

    /// Answers `rho/daemon/network/apply`.
    pub(in crate::app::daemon_host) async fn apply(
        &self,
    ) -> Result<DaemonNetworkApplyResponse, RpcError> {
        let network = self.network.apply().await.map_err(store_error)?;
        Ok(DaemonNetworkApplyResponse::new(network))
    }

    /// Answers `rho/daemon/service/on`. The daemon in the service does not
    /// know which store this one's environment chose, so the record says.
    pub(in crate::app::daemon_host) async fn turn_service_on(
        &self,
        caller: &Caller,
        params: DaemonServiceOnParams,
    ) -> Result<DaemonServiceOnResponse, RpcError> {
        let _one = self.turning.lock().await;
        if let Some(store) =
            credential_store::environment_backend().map_err(|error| store_error(error.into()))?
        {
            let kept = self.network.change(move |record| {
                changes::keep_store(record, store);
                Ok(())
            });
            kept.await
                .map_err(|error| store_error(error.context(NOT_CHANGED)))?;
        }
        self.service.turn_on(caller, params).await
    }

    /// Keeps older services from moving into this one, and waits for one that
    /// does.
    async fn hold_moves(&self) -> anyhow::Result<Held> {
        let paths = self.paths.clone();
        off_workers(move || replaced_services::hold(&paths))
            .await
            .map_err(|error| anyhow::anyhow!(error.message))?
    }

    /// Answers `rho/daemon/service/off`: stops listening for good and turns
    /// the service off. Tries both, as either alone leaves what a person
    /// wants gone, and no call turns one on meanwhile.
    pub(in crate::app::daemon_host) async fn turn_off(
        &self,
        caller: &Caller,
        params: DaemonServiceOffParams,
    ) -> Result<DaemonServiceOffResponse, RpcError> {
        let _one = self.turning.lock().await;
        // From before the record changes, or a move could add an address to it.
        let _held = self.hold_moves().await.inspect_err(warn_unheld);
        let stopped = self
            .network
            .change(|record| Ok(changes::clear(record)))
            .await
            .map_err(|error| store_error(error.context(NOT_CHANGED)));
        let turned_off = self.service.turn_off(caller, params).await;
        match (stopped, turned_off) {
            (Ok((was_set, _)), Ok(())) => Ok(DaemonServiceOffResponse::new(was_set)),
            (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
            (Err(stopped), Err(off)) => Err(RpcError {
                message: format!("{}; {}", stopped.message, off.message),
                ..off
            }),
        }
    }

    /// Answers `rho/mesh/listen`.
    pub(in crate::app::daemon_host) async fn listen(
        &self,
        params: MeshListenParams,
    ) -> Result<MeshListenResponse, ListenFailed> {
        let _one = self.turning.lock().await;
        // A bridge whose service rho is about to replace is stopped meanwhile,
        // which would read as one to start, as would one a person closed.
        let _held = self.hold_moves().await?;
        let paths = self.paths.clone();
        off_workers(move || old_servers::settle_closed(&paths))
            .await
            .map_err(failed)??;
        if let Some(listening) = listen::existing(&self.paths.home).await? {
            return Ok(listening);
        }
        if params.for_mcp {
            self.listen_for_mcp().await
        } else {
            self.listen_for_others().await
        }
    }

    /// Has other machines and devices reach this one.
    async fn listen_for_others(&self) -> Result<MeshListenResponse, ListenFailed> {
        self.network.apply().await?;
        let home = self.paths.home.clone();
        let reached = off_workers(move || reached::reached(&home))
            .await
            .map_err(failed)?
            .context(NOT_CHANGED)?;
        if let Reached::At(target) = &reached {
            return Ok(MeshListenResponse::already(target.url.to_string()));
        }
        match (find_overlay().await, reached) {
            (Ok(overlay), _) => self.turn_on(Some(overlay), AskedFor::Others).await,
            (Err(_), Reached::NotNow(address)) if !reached::has_address(address.ip()) => {
                let address = address.ip().to_string();
                Err(refused(ListenRefusal::AddressGone { address }))
            }
            (Err(why), _) => Err(refused(ListenRefusal::NoOverlayAddress { why })),
        }
    }

    /// Has MCP clients reach this machine, and says where: wherever devices do, or else on the
    /// overlay's address, or without one on loopback.
    async fn listen_for_mcp(&self) -> Result<MeshListenResponse, ListenFailed> {
        let changed = self.network.change(|record| {
            if let Some(record) = record {
                record.serve_mcp_beside_bridge();
            }
            Ok(())
        });
        let ((), status) = changed.await.context(NOT_CHANGED)?;
        if let Some(address) = mcp_address(&status, reached::has_address) {
            return Ok(MeshListenResponse::already(ws_url(address)?.to_string()));
        }
        self.turn_on(find_overlay().await.ok(), AskedFor::Mcp).await
    }

    /// Has the daemon listen on the overlay's address, or without one on
    /// loopback, and be kept running.
    async fn turn_on(
        &self,
        overlay: Option<Overlay>,
        asked: AskedFor,
    ) -> Result<MeshListenResponse, ListenFailed> {
        let port = listen_port()?;
        let home = self.paths.home.clone();
        let mcp_apart = off_workers(move || mcp_served_apart(&home, Some(std::process::id())))
            .await
            .map_err(failed)??;
        // Before a port opens, as a move into the service would close it
        // again, and as it can take seconds, which an answer to a device
        // whose address changes does not have.
        let kept = self.service.keep_running().await;
        let opened = self.open(overlay, port, mcp_apart, asked).await;
        let address = match opened {
            Ok(address) => address,
            Err(error) => {
                self.service.undo_keep_running(kept).await;
                return Err(error);
            }
        };
        let mut notes = notes(&kept, self.keyring_after_reboot().await);
        let program = || crate::daemon::started_path().ok();
        notes.extend(firewall::warning(address, program, || Some(std::process::id())).await);
        Ok(MeshListenResponse::started(ws_url(address)?.to_string()).with_notes(notes))
    }

    /// Adds the addresses to the record and listens there: where others
    /// connect, or this machine without an overlay. One that does not listen
    /// leaves the record as it was.
    async fn open(
        &self,
        overlay: Option<Overlay>,
        port: u16,
        mcp_apart: bool,
        asked: AskedFor,
    ) -> Result<SocketAddr, ListenFailed> {
        let wanted = overlay
            .as_ref()
            .map_or(Ipv4Addr::LOCALHOST, |found| found.ip);
        let wanted = SocketAddr::from((wanted, port));
        let edit = move |record: &mut Option<ListenRecord>| {
            Undo::of(record, |record| {
                // The store this daemon's environment chose, which the
                // service would not know.
                let record = changes::begun(record, credential_store::environment_backend()?);
                let hosts = overlay.as_ref().map(Overlay::names).unwrap_or_default();
                Ok(record.open(wanted, hosts, asked, mcp_apart, reached::is_taken)?)
            })
        };
        let (undo, status) = match self.network.change(edit).await {
            Ok(changed) => changed,
            Err(error) => {
                return Err(match error.downcast() {
                    Ok(NotOpened::Taken(address)) => refused(ListenRefusal::PortTaken {
                        address: address.to_string(),
                    }),
                    Ok(why @ NotOpened::McpOnly(_)) => refused(ListenRefusal::NotStarted {
                        why: why.to_string(),
                    }),
                    Err(error) => ListenFailed::Failed(error.context(NOT_CHANGED)),
                })
            }
        };
        let why = match opened(&status, wanted) {
            Ok(()) => return Ok(wanted),
            Err(why) => why.unwrap_or_else(|| format!("{wanted} did not open in time")),
        };
        let put_back = self.network.change(move |record| {
            undo.apply(record);
            Ok(())
        });
        if let Err(error) = put_back.await {
            tracing::warn!("could not undo listening for other machines: {error:#}");
        }
        Err(refused(ListenRefusal::NotStarted { why }))
    }

    /// Whether the tokens cannot be read after a reboot until a person logs
    /// in: the login keyring of a Linux desktop stays locked until then.
    async fn keyring_after_reboot(&self) -> bool {
        if !cfg!(target_os = "linux") {
            return false;
        }
        let home: PathBuf = self.paths.home.clone();
        off_workers(move || reached::token_store(&home))
            .await
            .is_ok_and(|store| matches!(store, Ok(Some(CredentialStoreBackend::Os))))
    }
}

/// Where MCP clients connect now, one other machines reach before loopback.
/// `here` tells whether this machine has an address.
fn mcp_address(status: &NetworkStatus, here: impl Fn(IpAddr) -> bool) -> Option<SocketAddr> {
    status
        .addresses
        .iter()
        .filter(|there| there.listening && there.serves.contains(&NetworkService::Mcp))
        .filter_map(|there| there.address.parse::<SocketAddr>().ok())
        // The socket outlives an address that went, as with Tailscale.
        .filter(|address| here(address.ip()))
        .min_by_key(|address| address.ip().to_canonical().is_loopback())
}

/// What a person should know of how rho keeps running, now that it listens.
fn notes(kept: &KeptRunning, keyring_after_reboot: bool) -> Vec<String> {
    let alone = "rho won't come back by itself after a reboot";
    let mut notes = Vec::new();
    match kept {
        KeptRunning::Already => {}
        KeptRunning::TurnedOn { after_logout, .. } => {
            notes.push("rho now also starts after a reboot; to undo this and stop accepting connections: `rho daemon service off`".to_owned());
            notes.extend(daemon_service::after_logout_text(*after_logout).map(str::to_owned));
        }
        KeptRunning::Disabled => {
            notes.push(format!("the rho service is disabled, so {alone}"));
        }
        KeptRunning::Impossible => notes.push(alone.to_owned()),
    }
    let starts_at_boot = match kept {
        KeptRunning::TurnedOn { after_logout, .. } => *after_logout != AfterLogout::Stops,
        KeptRunning::Already => true,
        KeptRunning::Disabled | KeptRunning::Impossible => false,
    };
    if starts_at_boot && keyring_after_reboot {
        notes.push("after a reboot, devices can connect once you log in to the desktop".to_owned());
    }
    notes
}

fn refused(refusal: ListenRefusal) -> ListenFailed {
    ListenFailed::Refused(refusal)
}

fn warn_unheld(error: &anyhow::Error) {
    let error = format!("{error:#}");
    tracing::warn!(%error, "an older rho service may move while the rho service is turned off");
}

fn failed(error: RpcError) -> ListenFailed {
    ListenFailed::Failed(anyhow::anyhow!(error.message))
}

#[cfg(test)]
#[path = "listening_tests.rs"]
mod tests;
