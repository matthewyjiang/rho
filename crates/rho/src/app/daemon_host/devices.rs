//! `rho/device/*`: the devices paired with the daemon's WebSocket bridge
//! (`docs/bridge.md`, "Pairing from a connected client"). Pairing mints a
//! one-time code in the credential store the daemon's config selects, which
//! the new device redeems on the bridge for a token of its own.
//!
//! Each call is logged with who made it, never with the code it mints, and
//! a failure is logged with why, as a pairing that did not happen leaves
//! nothing else behind.

use rho_protocol::{
    Caller, DevicePairParams, DevicePairResponse, DeviceService, ErrorCode, RpcError,
};

use super::{
    auth::off_workers,
    jobs::unix_now,
    mcp_secrets::{open_store, store_error},
};
use crate::app::daemon_http::{
    device_pair::{self, PairRefused},
    pairing_codes::DeviceName,
};

/// The daemon's answers to `rho/device/*`, which the machine hands out.
pub(super) struct Devices;

impl DeviceService for Devices {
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

/// Mints a code for a device `name`d, or naming itself, in the store the
/// daemon's config selects now.
async fn mint(name: Option<String>) -> Result<DevicePairResponse, RpcError> {
    let name = match name {
        Some(name) => DeviceName::chosen(name)
            .map_err(|error| RpcError::new(ErrorCode::InvalidParams, format!("{error:#}")))?,
        None => DeviceName::FromDevice,
    };
    off_workers(move || {
        open_store()?;
        let paired = device_pair::pair(name, unix_now()).map_err(|refused| match refused {
            PairRefused::NoBridge(why) => RpcError::new(ErrorCode::BridgeNotSetUp, why),
            PairRefused::Failed(error) => store_error(error),
        })?;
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
