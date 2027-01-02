//! Revoking a device everywhere (`docs/mesh.md`, "Revoking a device
//! everywhere"), both sides of it.
//!
//! On the machine a person revokes it on, `rho/device/revoke_everywhere`
//! ([`revoke_everywhere`]): each linked machine is owed the revoke in the
//! outbox first, so it is never lost, and sent it as it is connected and
//! its rho takes it ([`PeerCommand::RevokeDevice`]); then every device of
//! the client here is revoked at once. `rho/device/revokes` ([`revokes`])
//! lists, by client, the machines yet to answer, with how each is now, and
//! `rho/device/revokes/dismiss` ([`dismiss`]) forgets one whose machine
//! was unlinked before it answered, once a person saw it.
//!
//! On a linked machine, `rho/mesh/device/revoke`
//! ([`Mesh::revoke_for_peer`]): any linked machine's own connection may
//! ask, vouching or not, as taking access away only narrows what a device
//! may do. This machine revokes the client's devices here, and passes the
//! revoke on to no one.
//!
//! Both act on the store the last bridge to start here read its tokens
//! from, whether or not it runs now, as a device paired there gets in
//! again once it does. A machine where no bridge ever said which store it
//! reads has no device a client could reach it with: it revokes none, and
//! says so in its log.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_daemon_link::version::this_rho_is_older_than;
use rho_protocol::{
    Caller, DaemonId, DaemonIdentity, DeviceClientId, DeviceRevokeEverywhereParams,
    DeviceRevokeEverywhereResponse, DeviceRevokesDismissParams, DeviceRevokesDismissResponse,
    DeviceRevokesResponse, ErrorCode, LinkState, MeshDeviceRevokeParams, MeshDeviceRevokeResponse,
    PendingRevoke, PendingRevokeState, RevokePendingOn, RpcError,
};
use rho_providers::credentials::CredentialStore;

use super::{load_links, Mesh, Reach};
use crate::app::{
    daemon_host::{
        auth::off_workers, bridge_calls::log_failure, jobs::unix_now, mcp_secrets::store_error,
    },
    daemon_http::{bridge_store, devices},
    mcp_server::token_store::Accounts,
    mesh::{
        outbox::{CommandStall, Outbox, OwedCommand},
        peer_command::PeerCommand,
        supervisor::Links,
    },
};
use rho_daemon_link::daemon::DaemonPaths;

impl Mesh {
    /// Answers `rho/mesh/device/revoke` for `caller`, which must be a
    /// linked machine's own connection.
    pub(super) async fn revoke_for_peer(
        &self,
        caller: Caller,
        params: MeshDeviceRevokeParams,
    ) -> Result<MeshDeviceRevokeResponse, RpcError> {
        let peer = Self::calling_machine(&caller, rho_protocol::methods::MESH_DEVICE_REVOKE)?;
        let client_id = params.client_id;
        let revoking = client_id.clone();
        let revoked = off_workers(move || revoke_in(open_store()?, &revoking)).await?;
        let revoked = log_failure(&caller, "revoke a device a linked machine revoked", revoked)?;
        tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::revoke",
            machine = %peer.name,
            daemon = %peer.id,
            %client_id,
            ?revoked,
            "revoked the devices of a client a linked machine revoked everywhere"
        );
        Ok(MeshDeviceRevokeResponse::new(
            u32::try_from(revoked.len()).unwrap_or(u32::MAX),
        ))
    }
}

/// Answers `rho/device/revoke_everywhere` for `caller` through `reach`, if
/// this daemon keeps links.
pub(in crate::app::daemon_host) async fn revoke_everywhere(
    reach: Option<&Reach>,
    caller: &Caller,
    params: DeviceRevokeEverywhereParams,
) -> Result<DeviceRevokeEverywhereResponse, RpcError> {
    let outbox = reach_of(reach)?.outbox.clone();
    let client_id = params.client_id;
    let revoking = client_id.clone();
    let revoked = off_workers(move || {
        let _no_vouch_meanwhile = revoking_here();
        let machines: Vec<DaemonIdentity> = load_links()?
            .kept()
            .map(|link| DaemonIdentity::new(link.peer.id.clone(), link.name.clone()))
            .collect();
        let store = open_store();
        let device = store.as_ref().ok().and_then(Option::as_ref).and_then(|store| {
            devices::devices_of(store.as_ref(), &revoking)
                .unwrap_or_else(|error| {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::mesh::revoke", error = %format!("{error:#}"), "could not read what this machine calls the device revoked everywhere; listing the revoke by its client id");
                    Vec::new()
                })
                .into_iter()
                .next()
        });
        let command = PeerCommand::RevokeDevice {
            client_id: revoking.clone(),
            device,
            revoked_at: unix_now(),
        };
        outbox
            .command(&machines, &command)
            .map_err(|error| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!(
                        "could not keep the revoke owed to the linked machines, so nothing was revoked: {error:#}"
                    ),
                )
            })?;
        // Still holding `_no_vouch_meanwhile`, though the revoke may reach
        // a linked machine first.
        let revoked = store
            .and_then(|store| revoke_in(store, &revoking))
            .map_err(|error| {
            let message = format!(
                "the revoke is owed to the linked machines, which revoke the device as each is connected, but it could not be revoked here, so ask again: {}",
                error.message
            );
            RpcError { message, ..error }
        })?;
        Ok(DeviceRevokeEverywhereResponse::new(revoked, machines))
    })
    .await?;
    let revoked = log_failure(caller, "revoke a device everywhere", revoked)?;
    tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::revoke",
        connection = ?caller.connection,
        client = ?caller.client.name,
        by_device = ?caller.bridge_device(),
        %client_id,
        revoked = ?revoked.revoked,
        machines = ?revoked.machines.iter().map(|machine| &machine.name).collect::<Vec<_>>(),
        "revoked a device everywhere"
    );
    Ok(revoked)
}

/// Answers `rho/device/revokes` through `reach`: each client revoked
/// everywhere that some machines have yet to revoke, oldest first.
pub(in crate::app::daemon_host) fn revokes(
    reach: Option<&Reach>,
) -> Result<DeviceRevokesResponse, RpcError> {
    let Reach { links, outbox } = reach_of(reach)?;
    /// A client's revoke, as the machines owed it say so far.
    struct Grouped {
        at: u64,
        device: Option<String>,
        pending_on: Vec<RevokePendingOn>,
    }
    let mut by_client: BTreeMap<DeviceClientId, Grouped> = BTreeMap::new();
    for (machine, owed) in outbox.commands() {
        let OwedCommand {
            command,
            owed_to,
            unlinked,
        } = owed;
        let (client_id, device, revoked_at) = match &command {
            PeerCommand::RevokeDevice {
                client_id,
                device,
                revoked_at,
            } => (client_id.clone(), device.clone(), *revoked_at),
            PeerCommand::UnlinkPeer { .. } => continue,
        };
        let (name, state) = match unlinked {
            Some(since) => (owed_to, PendingRevokeState::Unlinked { since }),
            None => (
                links
                    .find(machine.as_str())
                    .map_or(owed_to, |linked| linked.name),
                waiting(links, outbox, &machine, &command),
            ),
        };
        let pending_on = RevokePendingOn::new(DaemonIdentity::new(machine, name), state);
        let revoke = by_client.entry(client_id).or_insert_with(|| Grouped {
            at: revoked_at,
            device: None,
            pending_on: Vec::new(),
        });
        // Revoked again since, the latest time and name stand.
        if revoked_at >= revoke.at {
            revoke.at = revoked_at;
            revoke.device = device.or(revoke.device.take());
        }
        revoke.pending_on.push(pending_on);
    }
    let mut revokes: Vec<PendingRevoke> = by_client
        .into_iter()
        .map(|(client_id, grouped)| {
            PendingRevoke::new(client_id, grouped.at, grouped.pending_on)
                .with_device(grouped.device)
        })
        .collect();
    revokes.sort_by_key(|revoke| revoke.at);
    Ok(DeviceRevokesResponse::new(revokes))
}

/// Answers `rho/device/revokes/dismiss` for `caller` through `reach`.
pub(in crate::app::daemon_host) async fn dismiss(
    reach: Option<&Reach>,
    caller: &Caller,
    params: DeviceRevokesDismissParams,
) -> Result<DeviceRevokesDismissResponse, RpcError> {
    let outbox = reach_of(reach)?.outbox.clone();
    let DeviceRevokesDismissParams {
        client_id, machine, ..
    } = params;
    let dismissing = machine.clone();
    let revoked = client_id.clone();
    let dismissed = off_workers(move || {
        outbox
            .dismiss(&dismissing, |command| match command {
                PeerCommand::RevokeDevice { client_id, .. } => *client_id == revoked,
                PeerCommand::UnlinkPeer { .. } => false,
            })
            .map_err(|error| RpcError::new(ErrorCode::InternalError, format!("{error:#}")))
    })
    .await?;
    let dismissed = log_failure(caller, "dismiss a revoke", dismissed)?;
    tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::revoke",
        connection = ?caller.connection,
        client = ?caller.client.name,
        %client_id,
        daemon = %machine,
        dismissed,
        "dismissed a revoke owed to a machine unlinked before it answered"
    );
    Ok(if dismissed {
        DeviceRevokesDismissResponse::dismissed()
    } else {
        DeviceRevokesDismissResponse::was_not_listed()
    })
}

/// Why linked machine `machine` has yet to answer `command`, which
/// `outbox` owes it: it is not connected, as its link's state says, or it
/// is, and its rho does not take the command, or refused it last.
fn waiting(
    links: &Links,
    outbox: &Outbox,
    machine: &DaemonId,
    command: &PeerCommand,
) -> PendingRevokeState {
    let link = links.view(machine).state;
    match link {
        LinkState::NeedsUpdate { ref version } if !this_rho_is_older_than(version) => {
            return PendingRevokeState::NeedsUpdate
        }
        LinkState::Online { .. } => {}
        _ => return PendingRevokeState::Waiting { link },
    }
    let Ok(connected) = links.link(machine) else {
        return PendingRevokeState::Waiting { link };
    };
    if !command.taken_by(connected.client.daemon_features()) {
        return PendingRevokeState::NeedsUpdate;
    }
    match outbox.stall(machine, command) {
        Some(CommandStall::NotTaken) => PendingRevokeState::NeedsUpdate,
        Some(CommandStall::Refused(message)) => PendingRevokeState::Refused { message },
        None => PendingRevokeState::Waiting { link },
    }
}

fn reach_of(reach: Option<&Reach>) -> Result<&Reach, RpcError> {
    reach.ok_or_else(|| {
        RpcError::new(
            ErrorCode::InternalError,
            "this daemon keeps no links to revoke a device over",
        )
    })
}

/// Held while a revoke everywhere is owed and done here, and while a vouch
/// checks that the client is still paired here before it hands out a code
/// another machine minted. A revoke is sent as soon as it is owed, so a
/// linked machine may revoke the client, then mint it a vouched code,
/// before this machine revoked it; holding this, the vouch either finds
/// the client revoked here and hands out nothing, or hands the code out
/// before the revoke is owed, which that machine's revoke then takes back.
/// Blocking.
pub(super) fn revoking_here() -> MutexGuard<'static, ()> {
    static REVOKING: Mutex<()> = Mutex::new(());
    REVOKING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Revokes every device client `client_id` paired as in `store`, if a
/// bridge ever started here: their names. Blocking.
fn revoke_in(
    store: Option<Arc<dyn CredentialStore>>,
    client_id: &DeviceClientId,
) -> Result<Vec<String>, RpcError> {
    match store {
        Some(store) => devices::revoke_client(&Accounts::of(store), client_id).map_err(store_error),
        None => Ok(Vec::new()),
    }
}

/// The store the last bridge to start here read its devices' tokens
/// from, whether or not it runs now, or none when no bridge ever said
/// which, as on a machine where none was set up: no device can reach it
/// then.
fn open_store() -> Result<Option<Arc<dyn CredentialStore>>, RpcError> {
    let paths = DaemonPaths::of_this_process().map_err(store_error)?;
    let store = bridge_store::open_recorded(&paths.home).map_err(store_error)?;
    if store.is_none() {
        tracing::info!(target: "rho_coding_agent::app::daemon_host::mesh::revoke",
            "no bridge ever started on this rho home, so no device of the client to revoke here"
        );
    }
    Ok(store)
}
