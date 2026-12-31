//! What `rho/device/*` and `rho/mesh/*` share: the credential store the
//! running bridge reads its tokens from, minting a one-time code there for
//! a device or a machine, and logging who asked, never a code or token.

use std::sync::Arc;

use rho_protocol::{Caller, ErrorCode, RpcError};
use rho_providers::credentials::CredentialStore;

use super::{jobs::unix_now, mcp_secrets::store_error};
use crate::app::daemon_http::{
    bridge_store,
    device_pair::{self, Minting, PairRefused, Paired},
};
use rho_daemon_link::daemon::DaemonPaths;

/// The credential store the bridge reads its tokens from, opened;
/// [`ErrorCode::BridgeNotSetUp`] when no running bridge recorded one, whose
/// message goes on to say `so`, what the daemon cannot do without it.
pub(super) fn open_bridge_store(so: &str) -> Result<Arc<dyn CredentialStore>, RpcError> {
    let paths = DaemonPaths::of_this_process().map_err(store_error)?;
    bridge_store::open(&paths.home)
        .map_err(store_error)?
        .ok_or_else(|| {
            RpcError::new(
                ErrorCode::BridgeNotSetUp,
                format!("no bridge that records which credential store it reads its tokens from runs on this rho home, so {so}; start the bridge, or restart it if it runs an earlier rho, or set one up with `rho daemon bridge setup`"),
            )
        })
}

/// Mints a code for `minting` where the running bridge redeems it, at the
/// address the bridge's record names (setup's, or a bridge's started by
/// hand). Blocking: run it off the workers.
pub(super) fn mint_code(minting: Minting) -> Result<Paired, RpcError> {
    let refused = |refused| match refused {
        PairRefused::NoBridge(why) => RpcError::new(ErrorCode::BridgeNotSetUp, why),
        PairRefused::Failed(error) => store_error(error),
    };
    // The bridge's address first: its refusal says more than the store's.
    let url = device_pair::bridge_url().map_err(refused)?;
    let store = open_bridge_store(match minting {
        Minting::Device(_) | Minting::Vouched(_) => "a device could not redeem a pairing code here",
        Minting::Link(_) | Minting::VouchedLink { .. } => {
            "another machine could not redeem a link code here"
        }
    })?;
    let paired = device_pair::pair(store.as_ref(), url, minting, unix_now()).map_err(refused)?;
    if paired.pruned > 0 {
        tracing::debug!(target: "rho_coding_agent::app::daemon_host::bridge_calls", pruned = paired.pruned, "pruned expired pairing codes");
    }
    Ok(paired)
}

/// Logs that `caller` did `what`.
pub(super) fn log_call(caller: &Caller, what: &str) {
    tracing::info!(target: "rho_coding_agent::app::daemon_host::bridge_calls",
        connection = ?caller.connection,
        client = ?caller.client.name,
        client_version = ?caller.client.version,
        by_device = ?caller.bridge_device(),
        "{what}"
    );
}

/// `answer`, logging why when `caller` could not `what`.
pub(super) fn log_failure<T>(
    caller: &Caller,
    what: &str,
    answer: Result<T, RpcError>,
) -> Result<T, RpcError> {
    if let Err(error) = &answer {
        tracing::warn!(target: "rho_coding_agent::app::daemon_host::bridge_calls",
            connection = ?caller.connection,
            code = error.code,
            why = %error.message,
            "could not {what}"
        );
    }
    answer
}

/// [`log_failure`], but that no bridge runs is logged only for debugging:
/// `rho machines pair --all` asks each second until one does, and tells the
/// person.
pub(super) fn log_polled<T>(
    caller: &Caller,
    what: &str,
    answer: Result<T, RpcError>,
) -> Result<T, RpcError> {
    match answer {
        Err(error) if error.error_code() == Some(ErrorCode::BridgeNotSetUp) => {
            tracing::debug!(target: "rho_coding_agent::app::daemon_host::bridge_calls", connection = ?caller.connection, why = %error.message, "could not {what}");
            Err(error)
        }
        answer => log_failure(caller, what, answer),
    }
}
