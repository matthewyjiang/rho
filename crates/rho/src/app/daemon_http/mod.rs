//! `rho daemon serve --http`: exposes the local Rho daemon's `rho-protocol`
//! JSON-RPC stream over HTTP WebSockets (`GET /ws`), so clients on hosts that
//! cannot use SSH can still speak the full daemon protocol.
//!
//! Each WebSocket text frame carries one JSON-RPC 2.0 message (up to
//! [`rho_protocol::MAX_LINE_BYTES`]), relayed directly to the local daemon's
//! private socket so the remote client performs `rho/hello` end-to-end with
//! the daemon. For methods that take a `ClientEnvironment`, the bridge
//! overlays the client's variables on top of the server host's environment so
//! remote clients on another OS do not need to supply the host's `PATH`.
//!
//! Security guards match `rho mcp serve --http`:
//! - binds only loopback or a private/overlay network address;
//! - validates `Host` (loopback, bound private IP, `--allow-host`) and refuses
//!   any `Origin` not listed in `--allow-origin`;
//! - authenticates every upgrade with a bearer token from `rho daemon token`
//!   (stored hashed in a dedicated credential-store account, read fresh per
//!   upgrade, and again when each WebSocket starts relaying and every few
//!   seconds while it is open, so a rotation or revocation refuses the next
//!   connection and closes the open ones with `1008`, and a store that
//!   cannot be read closes them with `1011`).

mod bridge;
pub(super) mod bridge_store;
pub(super) mod cli;
pub(super) mod device_origins;
pub(super) mod device_pair;
pub(super) mod devices;
pub(super) mod firewall;
pub(super) mod hosted;
mod link_redeem;
pub(super) mod listen;
#[cfg(any(target_os = "macos", test))]
mod macos_firewall;
pub(crate) mod macos_firewall_commands;
pub(super) mod pairing_codes;
pub(crate) mod peer;
pub(crate) use bridge::host_environment;
mod push_registrations;
pub(super) mod reached;
pub(super) mod redeem;
mod self_check;
pub(super) mod server;
pub(super) mod setup;
pub(super) mod setup_daemon;
pub(super) mod setup_overlay;
mod setup_service;
#[cfg(test)]
mod test_store;
pub(super) mod tokens;
#[cfg(any(windows, test))]
mod windows_firewall;

/// Where `service` has the bridge listen, if `rho daemon bridge setup` wrote
/// it. Blocking.
pub(super) fn setup_listens_on(
    service: &crate::daemon::ServiceFiles,
) -> anyhow::Result<Option<std::net::SocketAddr>> {
    let Some(installed) = setup_service::Installed::of(service)? else {
        return Ok(None);
    };
    Ok(installed.pair_with().ok().map(|pair_with| pair_with.listen))
}

/// Where devices are told to reach the bridge of `service`, where that is a
/// TLS proxy's address, if `rho daemon bridge setup` wrote it. Blocking.
pub(super) fn setup_proxy_url(
    service: &crate::daemon::ServiceFiles,
) -> anyhow::Result<Option<rho_protocol::BridgeUrl>> {
    let Some(installed) = setup_service::Installed::of(service)? else {
        return Ok(None);
    };
    let pair_with = installed.pair_with().ok();
    Ok(pair_with
        .map(|pair_with| pair_with.url)
        .filter(rho_protocol::BridgeUrl::is_secure))
}

/// Ends the bridge of `service` that its manager's stop leaves running, which
/// is so only under Task Scheduler. Blocking.
pub(super) fn end_set_up_bridge(service: &crate::daemon::ServiceFiles) -> anyhow::Result<()> {
    match (service.manager, setup_service::Installed::of(service)?) {
        (
            crate::daemon::ServiceManager::TaskScheduler,
            Some(setup_service::Installed::BySetup(text)),
        ) => setup::end_left_running(&text),
        _ => Ok(()),
    }
}

#[cfg(windows)]
pub(super) use windows_firewall::blocks_this_process as firewall_blocks_this_process;
