//! Where the clients of `rho mcp serve`'s tokens connect: once a token is
//! made, the daemon serves them over HTTP itself, unless a server beside it
//! does. It converges, so every `rho mcp token rotate` asks.

use std::net::{IpAddr, SocketAddr};

use rho_protocol::{
    methods::MeshListen, ClientError, MeshListenParams, NetworkService, NetworkStatus,
};

use crate::{
    app::{
        daemon_cli::{self, Reach},
        daemon_http::{reached::has_address, setup::set_up, setup_daemon::apply},
        machines_cli,
        mcp_server::mcp_served_apart,
    },
    daemon::{self, ConnectAs, DaemonPaths},
};

/// Has the daemon serve MCP clients and says on stderr where, or why not
/// yet: the token is saved either way.
pub(super) async fn serve_clients() {
    match served_at().await {
        Ok(Some(address)) => eprintln!("MCP clients connect to http://{address}/mcp"),
        Ok(None) => {}
        Err(why) => eprintln!("MCP clients can't connect yet: {why:#}"),
    }
}

/// The address the daemon serves MCP clients at; `None` where another
/// server is for that.
async fn served_at() -> anyhow::Result<Option<String>> {
    // No test opens a port it did not name.
    if cfg!(debug_assertions) && std::env::var_os("RHO_TEST_LISTEN_PORT").is_none() {
        return Ok(None);
    }
    let paths = DaemonPaths::of_this_process()?;
    if served_elsewhere(&paths)? {
        return Ok(None);
    }
    // As a person's frontend: an agent's connection may not change it.
    let client = daemon_cli::connect_with(Reach::StartIfNeeded, ConnectAs::Frontend)
        .await?
        .client;
    // First, so a daemon too old to listen refuses before anything changes.
    apply(&client).await?;
    let listening = client
        .request::<MeshListen>(&MeshListenParams::for_mcp())
        .await
        .map_err(|error| match error {
            // Its message is the whole sentence.
            ClientError::Rpc { error, .. } => anyhow::anyhow!(error.message),
            error => error.into(),
        })?;
    for note in machines_cli::listening_notes(&listening) {
        eprintln!("{note}");
    }
    address(&apply(&client).await?, has_address).map(Some)
}

/// Whether MCP clients have, or are to have, a server beside the daemon: one
/// that runs or is saved as a service, or a bridge with a service of its own,
/// which the daemon does not listen beside.
fn served_elsewhere(paths: &DaemonPaths) -> anyhow::Result<bool> {
    let daemon = daemon::lock_holder(paths).record().map(|record| record.pid);
    Ok(set_up()?.is_some() || mcp_served_apart(&paths.home, daemon)?)
}

/// Where MCP clients connect, one other machines reach before loopback; or
/// why they can't. `here` tells whether this machine has an address.
fn address(status: &NetworkStatus, here: impl Fn(IpAddr) -> bool) -> anyhow::Result<String> {
    let mcp = || {
        status
            .addresses
            .iter()
            .filter(|there| there.serves.contains(&NetworkService::Mcp))
    };
    let listening = mcp()
        .filter(|there| there.listening)
        .filter_map(|there| there.address.parse::<SocketAddr>().ok())
        // The socket outlives an address that went, as with Tailscale.
        .filter(|address| here(address.ip()))
        .min_by_key(|address| address.ip().to_canonical().is_loopback());
    if let Some(address) = listening {
        return Ok(address.to_string());
    }
    let why = mcp()
        .find_map(|there| there.problem.clone())
        .or_else(|| status.problem.clone());
    Err(anyhow::anyhow!(why.unwrap_or_else(|| {
        "no address opened in time; see `rho daemon status`".to_owned()
    })))
}

#[cfg(test)]
#[path = "mcp_cli_listen_tests.rs"]
mod tests;
