//! Where the clients of `rho mcp serve`'s tokens connect: once a token is
//! made, the daemon serves them over HTTP itself, unless a server beside it
//! does. It converges, so every `rho mcp token rotate` asks.

use rho_protocol::{methods::MeshListen, ClientError, MeshListenParams};

use crate::{
    app::{
        daemon_cli::{self, Reach},
        daemon_http::{
            setup::{may_open_ports, set_up},
            setup_daemon::apply,
        },
        machines_cli,
        mcp_server::mcp_served_apart,
    },
    daemon::{self, ConnectAs, DaemonPaths},
};

/// Has the daemon serve MCP clients and says on stderr where, or why not
/// yet: the token is saved either way. `bring_token` puts it where the
/// daemon, once it serves them, reads it.
pub(super) async fn serve_clients(bring_token: impl FnOnce() -> anyhow::Result<()>) {
    let served = match served_at().await {
        Ok(Some(address)) => bring_token().map(|()| Some(address)),
        nowhere => nowhere,
    };
    match served {
        Ok(Some(address)) => eprintln!("MCP clients connect to http://{address}/mcp"),
        Ok(None) => {}
        Err(why) => eprintln!("MCP clients can't connect yet: {why:#}"),
    }
}

/// The address the daemon serves MCP clients at; `None` where another
/// server is for that, or this rho may open no port.
async fn served_at() -> anyhow::Result<Option<String>> {
    if !may_open_ports() {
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
    Ok(Some(machines_cli::plain_address(&listening.url).to_owned()))
}

/// Whether MCP clients have, or are to have, a server beside the daemon: one
/// that runs or is saved as a service, or a bridge with a service of its own,
/// which the daemon does not listen beside.
fn served_elsewhere(paths: &DaemonPaths) -> anyhow::Result<bool> {
    let daemon = daemon::lock_holder(paths).record().map(|record| record.pid);
    Ok(set_up()?.is_some() || mcp_served_apart(&paths.home, daemon)?)
}
