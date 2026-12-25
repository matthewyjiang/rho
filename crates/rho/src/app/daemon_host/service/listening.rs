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
    io,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::PathBuf,
    sync::Arc,
};

use rho_protocol::{
    AfterLogout, DaemonNetworkApplyResponse, ListenRefusal, MeshListenParams, MeshListenResponse,
    NetworkAddress, NetworkStatus, RpcError,
};
use rho_providers::credentials::CredentialStoreBackend;

use super::{
    super::{auth::off_workers, mcp_secrets::store_error},
    HostedService,
};
use crate::{
    app::{
        daemon_http::{
            listen::{self, ListenFailed},
            reached::{self, Reached},
            server::ws_url,
            setup::listen_port,
            setup_overlay::{find_overlay, Overlay},
        },
        daemon_listen::{
            record::{ListenAddress, ListenRecord, Serves},
            NetworkHandle,
        },
        token_stores::mcp_served_apart,
    },
    credential_store,
    daemon::{own_service::Daemon, DaemonPaths},
    daemon_service::{self, KeptRunning},
};

/// The daemon's hold on where it listens and what keeps it running.
pub(in crate::app::daemon_host) struct Listening {
    paths: DaemonPaths,
    network: NetworkHandle,
    service: Arc<HostedService>,
    /// Held by the call that turns listening on: a second one would find the
    /// first's new address on the port and call it taken.
    turning_on: tokio::sync::Mutex<()>,
}

impl Listening {
    pub(in crate::app::daemon_host) fn new(
        paths: DaemonPaths,
        network: NetworkHandle,
        service: Arc<HostedService>,
    ) -> Self {
        Self {
            paths,
            network,
            service,
            turning_on: tokio::sync::Mutex::default(),
        }
    }

    /// Answers `rho/daemon/network/apply`.
    pub(in crate::app::daemon_host) async fn apply(
        &self,
    ) -> Result<DaemonNetworkApplyResponse, RpcError> {
        let network = self.network.apply().await.map_err(store_error)?;
        Ok(DaemonNetworkApplyResponse::new(network))
    }

    /// Stops listening for good; whether the daemon was set to.
    pub(in crate::app::daemon_host) async fn stop(&self) -> Result<bool, RpcError> {
        let _one = self.turning_on.lock().await;
        let stopped = self.network.change(|record| {
            let addresses = record.take().map(|record| record.addresses);
            Ok(addresses.is_some_and(|addresses| !addresses.is_empty()))
        });
        let (was_set, _) = stopped
            .await
            .map_err(|error| store_error(not_changed(error)))?;
        Ok(was_set)
    }

    /// Answers `rho/mesh/listen`.
    pub(in crate::app::daemon_host) async fn listen(
        &self,
        params: MeshListenParams,
    ) -> Result<MeshListenResponse, ListenFailed> {
        let _one = self.turning_on.lock().await;
        if let Some(listening) = listen::existing(&self.paths.home).await? {
            return Ok(listening);
        }
        let status = self.network.apply().await?;
        let home = self.paths.home.clone();
        let reached = off_workers(move || reached::reached(&home))
            .await
            .map_err(failed)?
            .map_err(not_changed)?;
        if let Reached::At(target) = &reached {
            return Ok(MeshListenResponse::already(target.url.to_string()));
        }
        if params.allow_loopback_only {
            if let Some(address) = listening(&status.addresses).next() {
                return Ok(MeshListenResponse::already(ws_url(address)?.to_string()));
            }
        }
        let overlay = match (find_overlay().await, reached) {
            (Ok(overlay), _) => Some(overlay),
            (Err(_), _) if params.allow_loopback_only => None,
            (Err(_), Reached::NotNow(address)) if !reached::has_address(address.ip()) => {
                let address = address.ip().to_string();
                return Err(refused(ListenRefusal::AddressGone { address }));
            }
            (Err(why), _) => return Err(refused(ListenRefusal::NoOverlayAddress { why })),
        };
        self.turn_on(overlay).await
    }

    /// Has the daemon listen on the overlay's address, or without one on
    /// loopback, and be kept running.
    async fn turn_on(&self, overlay: Option<Overlay>) -> Result<MeshListenResponse, ListenFailed> {
        let port = listen_port()?;
        let paths = self.paths.clone();
        let mcp_apart = off_workers(move || served_apart(&paths))
            .await
            .map_err(failed)??;
        // Before a port opens, as a move into the service would close it
        // again, and as it can take seconds, which an answer to a device
        // whose address changes does not have.
        let kept = self.service.keep_running().await;
        let opened = self.open(overlay, port, mcp_apart).await;
        let address = match opened {
            Ok(address) => address,
            Err(error) => {
                if matches!(kept, KeptRunning::TurnedOn(_)) {
                    self.service.undo_keep_running().await;
                }
                return Err(error);
            }
        };
        let mut notes = notes(&kept, self.keyring_after_reboot().await);
        notes.extend(listen::daemon_firewall_warning(address).await);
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
    ) -> Result<SocketAddr, ListenFailed> {
        let wanted = overlay
            .as_ref()
            .map_or(Ipv4Addr::LOCALHOST, |found| found.ip);
        let wanted = SocketAddr::from((wanted, port));
        let edit = move |record: &mut Option<ListenRecord>| {
            let before = record.clone();
            let new = record.is_none();
            let record = record.get_or_insert_default();
            if new {
                // The one this daemon's environment chose, which the service
                // would not know.
                record.credential_store = credential_store::environment_backend()?;
            }
            add(record, wanted, &overlay, mcp_apart, |address| {
                TcpListener::bind(address).map(drop)
            })?;
            Ok((before, record.clone()))
        };
        let ((before, after), status) = match self.network.change(edit).await {
            Ok(changed) => changed,
            Err(error) => {
                return Err(match error.downcast::<Taken>() {
                    Ok(Taken(address)) => refused(ListenRefusal::PortTaken {
                        address: address.to_string(),
                    }),
                    Err(error) => ListenFailed::Failed(not_changed(error)),
                })
            }
        };
        let why = match opened(&status, wanted) {
            Ok(address) => return Ok(address),
            Err(why) => why,
        };
        let put_back = self.network.change(move |record| {
            // Unless someone changed it since.
            if record.as_ref() == Some(&after) {
                *record = before;
            }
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

/// Another program has the port.
#[derive(Debug, thiserror::Error)]
#[error("another program listens on {0}")]
struct Taken(SocketAddr);

/// Adds what `record` lacks to have it listen on `wanted`: that address, with
/// the names `overlay` gives it, and for a machine that listens nowhere yet
/// loopback too, for its own programs, unless another has the port there. An
/// address that is there stays as it is. `free` tells whether one can be
/// listened on. With `mcp_apart`, a server beside the daemon serves MCP.
fn add(
    record: &mut ListenRecord,
    wanted: SocketAddr,
    overlay: &Option<Overlay>,
    mcp_apart: bool,
    free: impl Fn(SocketAddr) -> io::Result<()>,
) -> anyhow::Result<()> {
    let in_use = |address| {
        free(address).is_err_and(|error: io::Error| error.kind() == io::ErrorKind::AddrInUse)
    };
    let serves = if mcp_apart || record.addresses.iter().any(ListenAddress::serves_mcp) {
        Serves::Bridge
    } else {
        Serves::Both
    };
    let new = |address, allowed_hosts| ListenAddress {
        address,
        serves,
        url: None,
        allowed_hosts,
        allowed_origins: Vec::new(),
        environment: None,
    };
    let first = record.addresses.is_empty();
    match record
        .addresses
        .iter()
        .find(|entry| entry.address == wanted)
    {
        Some(there) if there.serves == Serves::Mcp => return Err(Taken(wanted).into()),
        Some(_) => {}
        None if in_use(wanted) => return Err(Taken(wanted).into()),
        None => {
            let names = overlay.as_ref().map(Overlay::names).unwrap_or_default();
            record.addresses.push(new(wanted, names));
        }
    }
    let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, wanted.port()));
    if first && wanted != loopback && !in_use(loopback) {
        record.addresses.push(new(loopback, Vec::new()));
    }
    Ok(())
}

/// Where the daemon listens now for the address `wanted`, or why it does not.
fn opened(status: &NetworkStatus, wanted: SocketAddr) -> Result<SocketAddr, String> {
    let is_wanted = |address: &SocketAddr| {
        address.ip() == wanted.ip() && (wanted.port() == 0 || address.port() == wanted.port())
    };
    if let Some(address) = listening(&status.addresses).find(is_wanted) {
        return Ok(address);
    }
    let there = status.addresses.iter().find(|there| {
        let address: Option<SocketAddr> = there.address.parse().ok();
        address.is_some_and(|address| is_wanted(&address))
    });
    Err(there
        .and_then(|there| there.problem.clone())
        .or_else(|| status.problem.clone())
        .unwrap_or_else(|| format!("{wanted} did not open in time")))
}

/// The addresses that take connections now.
fn listening(addresses: &[NetworkAddress]) -> impl Iterator<Item = SocketAddr> + '_ {
    addresses
        .iter()
        .filter(|address| address.listening)
        .filter_map(|address| address.address.parse().ok())
}

/// Whether a server beside the daemon serves MCP clients over HTTP. Blocking.
fn served_apart(paths: &DaemonPaths) -> anyhow::Result<bool> {
    mcp_served_apart(&paths.home, Some(std::process::id()))
}

/// What a person should know of how rho keeps running, now that it listens.
fn notes(kept: &KeptRunning, keyring_after_reboot: bool) -> Vec<String> {
    let alone = "rho won't come back by itself after a reboot";
    let mut notes = Vec::new();
    match kept {
        KeptRunning::Already => {}
        KeptRunning::TurnedOn(after_logout) => {
            notes.push("rho now also starts after a reboot; to undo this and stop accepting connections: `rho daemon service off`".to_owned());
            notes.extend(daemon_service::after_logout_text(*after_logout).map(str::to_owned));
        }
        KeptRunning::Disabled => {
            notes.push(format!("the rho service is disabled, so {alone}"));
        }
        KeptRunning::Impossible => notes.push(alone.to_owned()),
    }
    let starts_at_boot = match kept {
        KeptRunning::TurnedOn(after_logout) => *after_logout != AfterLogout::Stops,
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

fn failed(error: RpcError) -> ListenFailed {
    ListenFailed::Failed(anyhow::anyhow!(error.message))
}

fn not_changed(error: impl Into<anyhow::Error>) -> anyhow::Error {
    let error = error.into();
    anyhow::anyhow!("could not change where this machine accepts connections: {error:#}")
}

#[cfg(test)]
#[path = "listening_tests.rs"]
mod tests;
