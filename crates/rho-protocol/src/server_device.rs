//! The `rho/device/*` host calls ([`crate::methods::DEVICE_PAIR`] and
//! those to come): the [`DeviceService`] that answers them, and decoding
//! and running them for [`crate::server_host::HostCall`], behind one of its
//! variants.

use std::future::Future;

use serde_json::Value;

use crate::methods::*;
use crate::{
    server_codec::{decode_params, unsupported, Encoded},
    server_host::Caller,
    ConnectionId, ErrorCode, RpcError,
};

/// The daemon's answers to `rho/device/*`, the devices paired with its
/// WebSocket bridge, which [`crate::HostService::devices`] hands out. Each
/// method answers [`ErrorCode::MethodNotFound`] unless overridden. They are
/// host calls: see [`crate::HostService`]. An implementor logs who made
/// each call ([`Caller`]) and never logs a secret it hands out.
pub trait DeviceService: Send + Sync {
    /// Hears that the hello of `caller`'s connection, which names a bridge
    /// device ([`Caller::bridge_device`]), was accepted: the device is
    /// connected until [`Self::left`] hears of the connection. It runs in
    /// the connection's read loop, so it must return without waiting.
    fn bridged(&self, caller: &Caller) {
        let _ = caller;
    }

    /// Hears that `connection`, whose hello was accepted, left, whether or
    /// not it named a bridge device. It must return without waiting.
    fn left(&self, connection: ConnectionId) {
        let _ = connection;
    }

    /// Answers `rho/device/pair`: mints a one-time pairing code and answers
    /// the version-2 pairing string that holds it.
    fn pair(
        &self,
        caller: Caller,
        params: DevicePairParams,
    ) -> impl Future<Output = Result<DevicePairResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DEVICE_PAIR)
    }

    /// Answers `rho/device/list`: every paired device, and which is the
    /// caller's own ([`Caller::bridge_device`]).
    fn list(
        &self,
        caller: Caller,
        params: DeviceListParams,
    ) -> impl Future<Output = Result<DeviceListResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DEVICE_LIST)
    }

    /// Answers `rho/device/revoke`: deletes the device's token. Its open
    /// connections close once the bridge reads the tokens again, after
    /// this answer, the caller's own included.
    fn revoke(
        &self,
        caller: Caller,
        params: DeviceRevokeParams,
    ) -> impl Future<Output = Result<DeviceRevokeResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DEVICE_REVOKE)
    }

    /// Answers `rho/device/push/register`: registers the caller's own
    /// device ([`Caller::bridge_device`]) for push notifications, refusing
    /// a caller without one with [`ErrorCode::NotABridgeDevice`].
    fn push_register(
        &self,
        caller: Caller,
        params: DevicePushRegisterParams,
    ) -> impl Future<Output = Result<DevicePushRegisterResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DEVICE_PUSH_REGISTER)
    }

    /// Answers `rho/device/push/unregister`: stops push notifications to
    /// the caller's own device, as [`Self::push_register`] finds it.
    fn push_unregister(
        &self,
        caller: Caller,
        params: DevicePushUnregisterParams,
    ) -> impl Future<Output = Result<DevicePushUnregisterResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DEVICE_PUSH_UNREGISTER)
    }

    /// Answers `rho/device/push/reload`: reads push's setup again.
    fn push_reload(
        &self,
        caller: Caller,
        params: DevicePushReloadParams,
    ) -> impl Future<Output = Result<DevicePushReloadResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DEVICE_PUSH_RELOAD)
    }

    /// Answers `rho/device/vouch`: asks a linked machine for a one-time
    /// code that pairs the client the params name with it. Through the
    /// bridge, that client must be a device paired with this machine
    /// directly; on the daemon's own socket it need not be paired, but the
    /// bridge must run, else [`ErrorCode::BridgeNotSetUp`]. Refuses with
    /// [`ErrorCode::VouchRefused`] where that cannot be.
    fn vouch(
        &self,
        caller: Caller,
        params: DeviceVouchParams,
    ) -> impl Future<Output = Result<VouchedPairing, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DEVICE_VOUCH)
    }

    /// Answers `rho/device/revoke_everywhere`: revokes every device of the
    /// client the params name here, and owes each linked machine the
    /// revoke, which it sends as each is connected.
    fn revoke_everywhere(
        &self,
        caller: Caller,
        params: DeviceRevokeEverywhereParams,
    ) -> impl Future<Output = Result<DeviceRevokeEverywhereResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DEVICE_REVOKE_EVERYWHERE)
    }

    /// Answers `rho/device/revokes`: each client revoked everywhere that
    /// some machines have yet to revoke, and why each has yet to.
    fn revokes(
        &self,
        caller: Caller,
        params: DeviceRevokesParams,
    ) -> impl Future<Output = Result<DeviceRevokesResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DEVICE_REVOKES)
    }

    /// Answers `rho/device/revokes/dismiss`: forgets a revoke owed to a
    /// machine unlinked before it answered, once a person saw it.
    fn dismiss_revoke(
        &self,
        caller: Caller,
        params: DeviceRevokesDismissParams,
    ) -> impl Future<Output = Result<DeviceRevokesDismissResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(DEVICE_REVOKES_DISMISS)
    }
}

/// A `rho/device/*` call whose params decoded.
pub(crate) enum DeviceCall {
    Pair(DevicePairParams),
    List(DeviceListParams),
    Revoke(DeviceRevokeParams),
    PushRegister(DevicePushRegisterParams),
    PushUnregister(DevicePushUnregisterParams),
    PushReload(DevicePushReloadParams),
    Vouch(DeviceVouchParams),
    RevokeEverywhere(DeviceRevokeEverywhereParams),
    Revokes(DeviceRevokesParams),
    RevokesDismiss(DeviceRevokesDismissParams),
}

impl DeviceCall {
    /// Every method named under it is a device call.
    pub(crate) const PREFIX: &str = "rho/device/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one this crate does not know.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            DEVICE_PAIR => decode_params::<DevicePair>(params).map(Self::Pair),
            DEVICE_LIST => decode_params::<DeviceList>(params).map(Self::List),
            DEVICE_REVOKE => decode_params::<DeviceRevoke>(params).map(Self::Revoke),
            DEVICE_PUSH_REGISTER => {
                decode_params::<DevicePushRegister>(params).map(Self::PushRegister)
            }
            DEVICE_PUSH_UNREGISTER => {
                decode_params::<DevicePushUnregister>(params).map(Self::PushUnregister)
            }
            DEVICE_PUSH_RELOAD => decode_params::<DevicePushReload>(params).map(Self::PushReload),
            DEVICE_VOUCH => decode_params::<DeviceVouch>(params).map(Self::Vouch),
            DEVICE_REVOKE_EVERYWHERE => {
                decode_params::<DeviceRevokeEverywhere>(params).map(Self::RevokeEverywhere)
            }
            DEVICE_REVOKES => decode_params::<DeviceRevokes>(params).map(Self::Revokes),
            DEVICE_REVOKES_DISMISS => {
                decode_params::<DeviceRevokesDismiss>(params).map(Self::RevokesDismiss)
            }
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// Runs the call, which `caller` made, returning its answer.
    pub(crate) async fn run(
        self,
        devices: &impl DeviceService,
        caller: Caller,
    ) -> Result<Encoded, RpcError> {
        let call = caller.clone();
        match self {
            Self::Pair(params) => call.answer::<DevicePair>(devices.pair(caller, params).await),
            Self::List(params) => call.answer::<DeviceList>(devices.list(caller, params).await),
            Self::Revoke(params) => {
                call.answer::<DeviceRevoke>(devices.revoke(caller, params).await)
            }
            Self::PushRegister(params) => {
                call.answer::<DevicePushRegister>(devices.push_register(caller, params).await)
            }
            Self::PushUnregister(params) => {
                call.answer::<DevicePushUnregister>(devices.push_unregister(caller, params).await)
            }
            Self::PushReload(params) => {
                call.answer::<DevicePushReload>(devices.push_reload(caller, params).await)
            }
            Self::Vouch(params) => call.answer::<DeviceVouch>(devices.vouch(caller, params).await),
            Self::RevokeEverywhere(params) => call
                .answer::<DeviceRevokeEverywhere>(devices.revoke_everywhere(caller, params).await),
            Self::Revokes(params) => {
                call.answer::<DeviceRevokes>(devices.revokes(caller, params).await)
            }
            Self::RevokesDismiss(params) => {
                call.answer::<DeviceRevokesDismiss>(devices.dismiss_revoke(caller, params).await)
            }
        }
    }
}
