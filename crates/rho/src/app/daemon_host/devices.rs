//! `rho/device/*`: the devices paired with the daemon's WebSocket bridge
//! (`docs/bridge.md`, "Pairing from a connected client"). Pairing mints a
//! one-time code, which the new device redeems on the bridge for a token
//! of its own. Listing reads the tokens and marks the devices connected
//! now; revoking deletes one.
//!
//! Each acts on the credential store the bridge reads its tokens from, as
//! the bridge recorded it ([`bridge_store`]), never the daemon's own, which
//! may be another: a revoke there would answer `revoked` while the bridge
//! still accepted the token. A push registration is kept beside its
//! device's token. With no bridge's record, each is refused as
//! [`ErrorCode::BridgeNotSetUp`] and changes nothing.
//!
//! Each call is logged with who made it, never with the code it mints, and
//! a failure is logged with why, as a pairing that did not happen leaves
//! nothing else behind.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
};

use rho_protocol::{
    Caller, ConnectionId, DeviceListParams, DeviceListResponse, DevicePairParams,
    DevicePairResponse, DevicePushRegisterParams, DevicePushRegisterResponse,
    DevicePushReloadParams, DevicePushReloadResponse, DevicePushUnregisterParams,
    DevicePushUnregisterResponse, DeviceRevokeParams, DeviceRevokeResponse, DeviceService,
    ErrorCode, RpcError,
};
use rho_providers::credentials::CredentialStore;

use super::{
    auth::off_workers,
    jobs::unix_now,
    mcp_secrets::{open_store, store_error},
};
use crate::{
    app::daemon_http::{
        bridge_store,
        device_pair::{self, PairRefused},
        devices::{self, PushRefused},
        pairing_codes::DeviceName,
    },
    daemon::DaemonPaths,
};

/// The daemon's answers to `rho/device/*`, which the machine hands out,
/// and the bridge devices with a connection open now.
pub(super) struct Devices {
    /// Each open connection the bridge opened, and the device it named.
    bridged: Mutex<HashMap<ConnectionId, String>>,
    /// Push notifications, which `rho/device/push/reload` turns on and off.
    push: std::sync::Arc<crate::app::push::Push>,
}

impl Devices {
    /// The devices, whose `rho/device/push/reload` turns `push` on and off.
    /// Reads nothing: the daemon loads push's setup once it runs
    /// ([`reload_push`]).
    pub(super) fn new(push: std::sync::Arc<crate::app::push::Push>) -> Self {
        Self {
            bridged: Mutex::default(),
            push,
        }
    }

    /// The devices with a connection open now.
    fn connected(&self) -> BTreeSet<String> {
        self.bridged
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect()
    }
}

impl DeviceService for Devices {
    fn bridged(&self, caller: &Caller) {
        if let Some(device) = caller.bridge_device() {
            self.bridged
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(caller.connection, device.to_owned());
        }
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
        log_call(&caller, "listed the paired devices");
        let connected = self.connected();
        let listed = off_workers(move || {
            devices::list(open_bridge_store()?.as_ref(), &connected).map_err(store_error)
        })
        .await?;
        let listed = log_failure(&caller, "list the paired devices", listed)?;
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
            devices::revoke(open_bridge_store()?.as_ref(), &name).map_err(store_error)
        })
        .await?;
        let revoked = log_failure(&caller, "revoke a device", revoked)?;
        tracing::info!(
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
            let store = open_bridge_store()?;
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
        tracing::info!(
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
        tracing::info!(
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
            devices::unregister_push(open_bridge_store()?.as_ref(), &unregistering)
                .map_err(store_error)
        })
        .await?;
        let removed = log_failure(&caller, "unregister a device from push", removed)?;
        tracing::info!(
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
            Ok(_) => tracing::info!(
                connection = ?caller.connection,
                client = ?caller.client.name,
                client_version = ?caller.client.version,
                chosen_name = chosen,
                "minted a device pairing code"
            ),
            Err(error) => tracing::warn!(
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
}

/// The caller's own bridge device, which a push registration is always
/// for, or [`ErrorCode::NotABridgeDevice`] on a connection the bridge did
/// not open, logged as a refusal to `what`.
fn own_device(caller: &Caller, what: &str) -> Result<String, RpcError> {
    caller.bridge_device().map(str::to_owned).ok_or_else(|| {
        tracing::warn!(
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

/// Logs that `caller` asked for `what`.
fn log_call(caller: &Caller, what: &str) {
    tracing::info!(
        connection = ?caller.connection,
        client = ?caller.client.name,
        client_version = ?caller.client.version,
        by_device = ?caller.bridge_device(),
        "{what}"
    );
}

/// `answer`, logging why when `caller` could not `what`.
fn log_failure<T>(caller: &Caller, what: &str, answer: Result<T, RpcError>) -> Result<T, RpcError> {
    if let Err(error) = &answer {
        tracing::warn!(
            connection = ?caller.connection,
            code = error.code,
            why = %error.message,
            "could not {what}"
        );
    }
    answer
}

/// The credential store the bridge reads its tokens from, opened;
/// [`ErrorCode::BridgeNotSetUp`] when no bridge recorded one.
fn open_bridge_store() -> Result<Arc<dyn CredentialStore>, RpcError> {
    let paths = DaemonPaths::of_this_process().map_err(store_error)?;
    bridge_store::open(&paths.home)
        .map_err(store_error)?
        .ok_or_else(|| {
            RpcError::new(
                ErrorCode::BridgeNotSetUp,
                "no bridge that records which credential store it reads its tokens from runs on this rho home, so the daemon cannot tell where its devices are; start the bridge, or restart it if it runs an earlier rho, or set one up with `rho daemon bridge setup`",
            )
        })
}

/// Mints a code for a device `name`d, or naming itself, in the store the
/// bridge redeems it in.
async fn mint(name: Option<String>) -> Result<DevicePairResponse, RpcError> {
    let name = match name {
        Some(name) => DeviceName::chosen(name)
            .map_err(|error| RpcError::new(ErrorCode::InvalidParams, format!("{error:#}")))?,
        None => DeviceName::FromDevice,
    };
    let refused = |refused| match refused {
        PairRefused::NoBridge(why) => RpcError::new(ErrorCode::BridgeNotSetUp, why),
        PairRefused::Failed(error) => store_error(error),
    };
    off_workers(move || {
        // The setup's record first: its refusal says more than the store's.
        let url = device_pair::bridge_url().map_err(refused)?;
        let store = open_bridge_store()?;
        let paired = device_pair::pair(store.as_ref(), url, name, unix_now()).map_err(refused)?;
        if paired.pruned > 0 {
            tracing::debug!(pruned = paired.pruned, "pruned expired pairing codes");
        }
        Ok(DevicePairResponse::new(
            paired.pairing.to_string(),
            paired.expires_at,
        ))
    })
    .await?
}
