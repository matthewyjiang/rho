//! Where the clients of `rho mcp serve`'s tokens connect: once a token is
//! made, the daemon serves them over HTTP itself, unless a server beside it
//! does. It converges, so every `rho mcp token rotate` asks.

use anyhow::Context as _;
use rho_protocol::{methods::MeshListen, MeshListenParams, NetworkService, NetworkStatus};

use crate::{
    app::{
        daemon_cli::{self, Reach},
        daemon_http::{self, setup::SetUp, setup_daemon::apply},
        daemon_listen::record::{self, Serves},
        machines_cli,
        token_stores::mcp_served_apart,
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
    let mut status = apply(&client).await?;
    if !serves_mcp(&status) {
        // Where devices connect, MCP clients do too.
        if serve_beside_bridge(&paths)? {
            status = apply(&client).await?;
        } else {
            let params = MeshListenParams::default().allowing_loopback_only();
            let listening =
                client
                    .request::<MeshListen>(&params)
                    .await
                    .map_err(|error| match error {
                        rho_protocol::ClientError::Rpc { error, .. } => {
                            anyhow::anyhow!(error.message)
                        }
                        error => error.into(),
                    })?;
            for note in machines_cli::listening_notes(&listening) {
                eprintln!("{note}");
            }
            status = apply(&client).await?;
        }
    }
    address(&status).map(Some)
}

/// Whether MCP clients have, or are to have, a server beside the daemon: one
/// that runs or is saved as a service, or a bridge with a service of its own,
/// which the daemon does not listen beside.
fn served_elsewhere(paths: &DaemonPaths) -> anyhow::Result<bool> {
    let daemon = daemon::lock_holder(paths).record().map(|record| record.pid);
    let bridge: Option<SetUp> = daemon_http::setup::set_up()?;
    Ok(bridge.is_some() || mcp_served_apart(&paths.home, daemon)?)
}

/// Has each address that serves the bridge serve MCP clients too; whether
/// one does.
fn serve_beside_bridge(paths: &DaemonPaths) -> anyhow::Result<bool> {
    record::change(&paths.state_dir, |record| {
        let addresses = record.iter_mut().flat_map(|record| &mut record.addresses);
        let mut bridged = false;
        for entry in addresses.filter(|entry| entry.serves_bridge()) {
            entry.serves = Serves::Both;
            bridged = true;
        }
        Ok(bridged)
    })
    .context("could not change where this machine accepts connections")
}

fn serves_mcp(status: &NetworkStatus) -> bool {
    status
        .addresses
        .iter()
        .any(|there| there.serves.contains(&NetworkService::Mcp))
}

/// Where MCP clients connect, one other machines reach before loopback; or
/// why they can't.
fn address(status: &NetworkStatus) -> anyhow::Result<String> {
    let mcp = || {
        status
            .addresses
            .iter()
            .filter(|there| there.serves.contains(&NetworkService::Mcp))
    };
    let loopback = |address: &str| {
        address
            .parse::<std::net::SocketAddr>()
            .is_ok_and(|address| address.ip().to_canonical().is_loopback())
    };
    let listening = mcp()
        .filter(|there| there.listening)
        .min_by_key(|there| loopback(&there.address));
    if let Some(there) = listening {
        return Ok(there.address.clone());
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
