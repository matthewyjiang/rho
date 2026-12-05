//! The `rho/device/*` host calls ([`crate::methods::DEVICE_PAIR`] and
//! those to come): the [`DeviceService`] that answers them, and decoding
//! and running them for [`crate::server_host::HostCall`], behind one of its
//! variants.

use std::future::Future;

use serde_json::Value;

use crate::methods::*;
use crate::{
    server_codec::{decode_params, unsupported},
    server_host::Caller,
    ErrorCode, RpcError,
};

/// The daemon's answers to `rho/device/*`, the devices paired with its
/// WebSocket bridge, which [`crate::HostService::devices`] hands out. Each
/// method answers [`ErrorCode::MethodNotFound`] unless overridden. They are
/// host calls: see [`crate::HostService`]. An implementor logs who made
/// each call ([`Caller`]) and never logs a secret it hands out.
pub trait DeviceService: Send + Sync {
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
}

/// A `rho/device/*` call whose params decoded.
pub(crate) enum DeviceCall {
    Pair(DevicePairParams),
}

impl DeviceCall {
    /// Every method named under it is a device call.
    pub(crate) const PREFIX: &str = "rho/device/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one this crate does not know.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            DEVICE_PAIR => decode_params::<DevicePair>(params).map(Self::Pair),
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
    ) -> Result<Value, RpcError> {
        let call = caller.clone();
        match self {
            Self::Pair(params) => call.answer::<DevicePair>(devices.pair(caller, params).await),
        }
    }
}
