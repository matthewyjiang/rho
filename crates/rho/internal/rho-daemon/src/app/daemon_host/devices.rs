//! `rho/device/*`: the devices paired with the daemon's WebSocket bridge
//! (`docs/bridge.md`, "Pairing from a connected client"). Pairing mints a
//! one-time code, which the new device redeems on the bridge for a token
//! of its own. Listing reads the tokens, and the machines linked with this
//! one, and marks those connected now; revoking deletes a device's token,
//! never a link. Vouching for a device to a linked machine asks that
//! machine for a code over the link (`mesh::vouch`), and revoking one
//! everywhere owes each linked machine the revoke (`mesh::revoke`).
//!
//! Each acts on the credential store the bridge reads its tokens from, as
//! the bridge recorded it ([`bridge_store`]), never the daemon's own, which
//! may be another: a revoke there would answer `revoked` while the bridge
//! still accepted the token. A push registration is kept beside its
//! device's token. With no running bridge's record, each is refused as
//! [`ErrorCode::BridgeNotSetUp`] and changes nothing, save revoking a
//! device everywhere, which acts on the store the last bridge to start
//! read, so a stopped bridge holds no revoke back (`mesh::revoke`).
//!
//! Each call but listing is logged with who made it, never with the code it
//! mints, and a failure is logged with why, as a pairing that did not
//! happen leaves nothing else behind.

use std::{collections::HashMap, sync::Mutex};

use super::{
    auth::off_workers,
    bridge_calls::{log_call, log_failure, log_polled, mint_code, open_bridge_store},
    mcp_secrets::{open_store, store_error},
    mesh::{revoke, vouch, Reach},
};
use crate::app::daemon_http::{
    device_pair::Minting,
    devices::{self, Connected, PushRefused},
    pairing_codes::DeviceName,
};
use rho_protocol::{
    Caller, ConnectionId, DaemonId, DeviceListParams, DeviceListResponse, DevicePairParams,
    DevicePairResponse, DevicePushRegisterParams, DevicePushRegisterResponse,
    DevicePushReloadParams, DevicePushReloadResponse, DevicePushUnregisterParams,
    DevicePushUnregisterResponse, DeviceRevokeEverywhereParams, DeviceRevokeEverywhereResponse,
    DeviceRevokeParams, DeviceRevokeResponse, DeviceRevokesDismissParams,
    DeviceRevokesDismissResponse, DeviceRevokesParams, DeviceRevokesResponse, DeviceService,
    DeviceVouchParams, ErrorCode, RpcError, VouchedPairing,
};

/// The daemon's answers to `rho/device/*`, which the machine hands out,
/// and the bridge devices with a connection open now.
pub(super) struct Devices {
    /// Each open connection the bridge opened, and who it named.
    bridged: Mutex<HashMap<ConnectionId, Bridged>>,
    /// Push notifications, which `rho/device/push/reload` turns on and off.
    push: std::sync::Arc<crate::app::push::Push>,
    /// What `rho/device/vouch` and revoking a device everywhere reach
    /// linked machines with; none for a test's machine, which links
    /// nothing.
    mesh: Option<Reach>,
}

impl Devices {
    /// The devices, whose `rho/device/push/reload` turns `push` on and off.
    /// Reads nothing: the daemon loads push's setup once it runs
    /// ([`reload_push`]).
    pub(super) fn new(push: std::sync::Arc<crate::app::push::Push>) -> Self {
        Self {
            bridged: Mutex::default(),
            push,
            mesh: None,
        }
    }

    /// Turns push on and off with `push` from now on.
    pub(super) fn push_with(&mut self, push: std::sync::Arc<crate::app::push::Push>) {
        self.push = push;
    }

    /// Vouches for devices, and revokes them everywhere, through `mesh`.
    pub(super) fn reach_mesh(&mut self, mesh: Option<Reach>) {
        self.mesh = mesh;
    }

    /// The devices and linked machines with a connection open now.
    fn connected(&self) -> Connected {
        let mut connected = Connected::default();
        for bridged in self
            .bridged
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
        {
            match bridged {
                Bridged::Device(name) => connected.devices.insert(name.clone()),
                Bridged::Machine(id) => connected.machines.insert(id.clone()),
            };
        }
        connected
    }
}

/// Who opened a connection through the bridge.
enum Bridged {
    /// A paired device, by its token's name.
    Device(String),
    /// A linked machine, by its daemon's id.
    Machine(DaemonId),
}

impl DeviceService for Devices {
    fn bridged(&self, caller: &Caller) {
        let bridged = match (caller.bridge_peer(), caller.bridge_device()) {
            (Some(peer), _) => Bridged::Machine(peer.id.clone()),
            (None, Some(device)) => Bridged::Device(device.to_owned()),
            (None, None) => return,
        };
        self.bridged
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(caller.connection, bridged);
    }

    fn left(&self, connection: ConnectionId) {
        self.bridged
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&connection);
    }

    async fn list(
        &self,
        caller: Caller,
        _: DeviceListParams,
    ) -> Result<DeviceListResponse, RpcError> {
        // `rho machines pair` and `pair --all` ask each second while they wait.
        tracing::debug!(target: "rho_coding_agent::app::daemon_host::devices", connection = ?caller.connection, "listed the paired devices");
        let connected = self.connected();
        let listed = off_workers(move || {
            devices::list(open_bridge_store(NO_DEVICES)?.as_ref(), &connected).map_err(store_error)
        })
        .await?;
        let listed = log_polled(&caller, "list the paired devices", listed)?;
        Ok(DeviceListResponse::listing(listed)
            .with_this_device(caller.bridge_device().map(str::to_owned)))
    }

    async fn revoke(
        &self,
        caller: Caller,
        params: DeviceRevokeParams,
    ) -> Result<DeviceRevokeResponse, RpcError> {
        let DeviceRevokeParams { name, .. } = params;
        let device = name.clone();
        let revoked = off_workers(move || {
            devices::revoke(open_bridge_store(NO_DEVICES)?.as_ref(), &name).map_err(store_error)
        })
        .await?;
        let revoked = log_failure(&caller, "revoke a device", revoked)?;
        tracing::info!(target: "rho_coding_agent::app::daemon_host::devices",
            connection = ?caller.connection,
            client = ?caller.client.name,
            client_version = ?caller.client.version,
            by_device = ?caller.bridge_device(),
            device = %device,
            revoked,
            "revoked a paired device"
        );
        Ok(if revoked {
            DeviceRevokeResponse::revoked()
        } else {
            DeviceRevokeResponse::was_not_paired()
        })
    }

    async fn push_register(
        &self,
        caller: Caller,
        params: DevicePushRegisterParams,
    ) -> Result<DevicePushRegisterResponse, RpcError> {
        let device = own_device(&caller, "register for push")?;
        let DevicePushRegisterParams {
            token,
            push_environment: environment,
            key,
            ..
        } = params;
        let registering = device.clone();
        let moved = off_workers(move || {
            let store = open_bridge_store(NO_DEVICES)?;
            devices::register_push(store.as_ref(), &registering, token, environment, key).map_err(
                |refused| {
                    match refused {
                        PushRefused::Invalid(why) => RpcError::new(ErrorCode::InvalidParams, why),
                        // Revoked while it registered: it is no bridge device now.
                        refused @ PushRefused::NotPaired(_) => {
                            RpcError::new(ErrorCode::NotABridgeDevice, refused.to_string())
                        }
                        PushRefused::Failed(error) => store_error(error),
                    }
                },
            )
        })
        .await?;
        let moved = log_failure(&caller, "register a device for push", moved)?;
        tracing::info!(target: "rho_coding_agent::app::daemon_host::devices",
            connection = ?caller.connection,
            device = %device,
            ?environment,
            moved_from = ?moved,
            "registered a device for push"
        );
        Ok(DevicePushRegisterResponse::registered(device).with_moved_from(moved))
    }

    async fn push_reload(
        &self,
        caller: Caller,
        _: DevicePushReloadParams,
    ) -> Result<DevicePushReloadResponse, RpcError> {
        log_call(&caller, "reloaded push's setup");
        let push = std::sync::Arc::clone(&self.push);
        let reloaded = off_workers(move || {
            // Push's own setup is the daemon's, in its own store; only the
            // devices are the bridge's. One that does not open leaves push
            // off, said.
            open_store()?;
            super::push::reload_push(&push).map_err(|error| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("push stays off: {error:#}"),
                )
            })
        })
        .await?;
        let on = log_failure(&caller, "reload push's setup", reloaded)?;
        tracing::info!(target: "rho_coding_agent::app::daemon_host::devices",
            on,
            "push notifications are {}",
            if on { "on" } else { "off" }
        );
        Ok(if on {
            DevicePushReloadResponse::on()
        } else {
            DevicePushReloadResponse::off()
        })
    }

    async fn push_unregister(
        &self,
        caller: Caller,
        _: DevicePushUnregisterParams,
    ) -> Result<DevicePushUnregisterResponse, RpcError> {
        let device = own_device(&caller, "unregister from push")?;
        let unregistering = device.clone();
        let removed = off_workers(move || {
            devices::unregister_push(open_bridge_store(NO_DEVICES)?.as_ref(), &unregistering)
                .map_err(store_error)
        })
        .await?;
        let removed = log_failure(&caller, "unregister a device from push", removed)?;
        tracing::info!(target: "rho_coding_agent::app::daemon_host::devices",
            connection = ?caller.connection,
            device = %device,
            unregistered = removed,
            "unregistered a device from push"
        );
        Ok(if removed {
            DevicePushUnregisterResponse::unregistered()
        } else {
            DevicePushUnregisterResponse::was_not_registered()
        })
    }

    async fn pair(
        &self,
        caller: Caller,
        params: DevicePairParams,
    ) -> Result<DevicePairResponse, RpcError> {
        let DevicePairParams { name, .. } = params;
        let chosen = name.is_some();
        let answer = mint(name).await;
        match &answer {
            Ok(_) => tracing::info!(target: "rho_coding_agent::app::daemon_host::devices",
                connection = ?caller.connection,
                client = ?caller.client.name,
                client_version = ?caller.client.version,
                chosen_name = chosen,
                "minted a device pairing code"
            ),
            Err(error) => tracing::warn!(target: "rho_coding_agent::app::daemon_host::devices",
                connection = ?caller.connection,
                client = ?caller.client.name,
                client_version = ?caller.client.version,
                code = error.code,
                why = %error.message,
                "could not mint a device pairing code"
            ),
        }
        answer
    }

    async fn vouch(
        &self,
        caller: Caller,
        params: DeviceVouchParams,
    ) -> Result<VouchedPairing, RpcError> {
        vouch::vouch(self.mesh.as_ref().map(|mesh| &mesh.links), &caller, params).await
    }

    async fn revoke_everywhere(
        &self,
        caller: Caller,
        params: DeviceRevokeEverywhereParams,
    ) -> Result<DeviceRevokeEverywhereResponse, RpcError> {
        revoke::revoke_everywhere(self.mesh.as_ref(), &caller, params).await
    }

    async fn revokes(
        &self,
        caller: Caller,
        _: DeviceRevokesParams,
    ) -> Result<DeviceRevokesResponse, RpcError> {
        log_failure(
            &caller,
            "list the revokes owed",
            revoke::revokes(self.mesh.as_ref()),
        )
    }

    async fn dismiss_revoke(
        &self,
        caller: Caller,
        params: DeviceRevokesDismissParams,
    ) -> Result<DeviceRevokesDismissResponse, RpcError> {
        revoke::dismiss(self.mesh.as_ref(), &caller, params).await
    }
}

/// The caller's own bridge device, which a push registration is always
/// for, or [`ErrorCode::NotABridgeDevice`] on a connection the bridge did
/// not open, logged as a refusal to `what`.
fn own_device(caller: &Caller, what: &str) -> Result<String, RpcError> {
    caller.bridge_device().map(str::to_owned).ok_or_else(|| {
        tracing::warn!(target: "rho_coding_agent::app::daemon_host::devices",
            connection = ?caller.connection,
            client = ?caller.client.name,
            "refused to {what}: the connection did not come through the bridge"
        );
        RpcError::new(
            ErrorCode::NotABridgeDevice,
            format!("only a device connected through the bridge with its own token may {what}"),
        )
    })
}

/// What the daemon cannot do without the bridge's store, as
/// [`open_bridge_store`] says.
const NO_DEVICES: &str = "the daemon cannot tell where its devices are";

/// Mints a code for a device `name`d, or naming itself, in the store the
/// bridge redeems it in.
async fn mint(name: Option<String>) -> Result<DevicePairResponse, RpcError> {
    let name = match name {
        Some(name) => DeviceName::chosen(name)
            .map_err(|error| RpcError::new(ErrorCode::InvalidParams, format!("{error:#}")))?,
        None => DeviceName::FromDevice,
    };
    off_workers(move || {
        let paired = mint_code(Minting::Device(name))?;
        Ok(DevicePairResponse::new(
            paired.pairing.to_string(),
            paired.expires_at,
        ))
    })
    .await?
}
