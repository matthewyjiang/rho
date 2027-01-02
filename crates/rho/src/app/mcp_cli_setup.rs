//! `rho mcp setup` and `remove`: has the daemon serve MCP itself
//! (`rho_daemon::app::daemon_listen`), kept running by `rho daemon service`.

use std::net::SocketAddr;

use anyhow::Context as _;
use rho_protocol::{methods, NetworkService, StatusParams};

use super::serve;
use crate::{
    app::{
        daemon_cli::setup::{service, Service, NO_SERVICE},
        removed_servers::mcp_service_note,
    },
    cli::{Cli, McpSetupArgs},
};
use rho_daemon::app::{
    daemon_http::{
        self_check::{PROBE_INTERVAL, PROBE_TIMEOUT},
        setup::{ensure_port, store_to_name},
    },
    daemon_listen::{
        check,
        record::{self, ListenAddress, ListenRecord, Serves},
    },
    mcp_server::{Settings, ENDPOINT},
};
use rho_daemon_link::daemon::DaemonPaths;
use rho_daemon_link::daemon_connect;
use rho_sessions::app::config_repository::ConfigRepository;

pub(super) async fn setup(args: &McpSetupArgs, cli: &Cli) -> anyhow::Result<()> {
    let listen = args.http;
    ensure_port(listen, /*default*/ 8765)?;
    let settings = Settings {
        max_watches: args.max_watches,
        ..serve::settings(&args.limits)?
    };
    let mcp = ListenAddress {
        address: listen,
        serves: Serves::Mcp,
        allowed_hosts: args.allow_host.clone(),
        allowed_origins: args.allow_origin.clone(),
        environment: None,
        url: None,
    };
    check(&mcp)?;
    let store = ConfigRepository::new(cli.config.clone()).open_credential_store()?;
    let named = store_to_name(Some(store)).await?;
    let state_dir = DaemonPaths::of_this_process()?.state_dir;
    let served = ListenRecord::load(&state_dir)?.serving(Serves::mcp);
    if served.is_none_or(|on| on.address != listen) {
        std::net::TcpListener::bind(listen).with_context(|| {
            let hint = mcp_service_note();
            let hint = hint.unwrap_or_else(|| "pass --http with a free port".to_owned());
            format!("could not listen on {listen}, so nothing was changed; {hint}")
        })?;
    }
    // First, as it may move a bridge, whose store the record then keeps.
    if !args.no_service {
        service(Service::On).await?;
    }
    let before = record::read(&state_dir);
    let mut record = ListenRecord::load(&state_dir)?;
    record.mcp = settings;
    record.replace(Serves::Mcp, Some(mcp), named)?;
    anyhow::ensure!(
        record.credential_store == named || record.credential_store == Some(store),
        "the bridge reads another credential store than this command; run it with the RHO_CREDENTIAL_STORE and --config the bridge was set up with"
    );
    record.save(&state_dir)?;
    if let Err(error) = wait_serving(listen).await {
        record::write(&state_dir, &before)?;
        return Err(error);
    }
    println!("the daemon serves MCP on http://{listen}{ENDPOINT}; `rho mcp token rotate <name>` makes a token for a host");
    if args.no_service {
        println!("{NO_SERVICE}");
    }
    Ok(())
}

/// Waits until the daemon takes MCP clients on `listen`.
async fn wait_serving(listen: SocketAddr) -> anyhow::Result<()> {
    let started = tokio::time::Instant::now();
    loop {
        let client = daemon_connect::connect().await?.client;
        let status = client.request::<methods::StatusAnswered>(&StatusParams {});
        let network = status.await?.network;
        let addresses = network.into_iter().flat_map(|network| network.addresses);
        let found = addresses
            .filter(|on| on.serves.contains(&NetworkService::Mcp))
            .find(|on| on.address == listen.to_string());
        if found.as_ref().is_some_and(|on| on.listening) {
            return Ok(());
        }
        if started.elapsed() >= PROBE_TIMEOUT {
            let why = found.and_then(|on| on.problem);
            let why = why.unwrap_or_else(|| "see ~/.rho/state/logs/daemon.log".to_owned());
            anyhow::bail!("the daemon did not serve MCP on {listen} within PROBE_TIMEOUT ({PROBE_TIMEOUT:?}): {why}");
        }
        tokio::time::sleep(PROBE_INTERVAL).await;
    }
}

pub(super) fn remove() -> anyhow::Result<()> {
    let state_dir = DaemonPaths::of_this_process()?.state_dir;
    let mut record = ListenRecord::load(&state_dir)?;
    record.mcp = Default::default();
    record.replace(Serves::Mcp, None, /*credential_store*/ None)?;
    record.save(&state_dir)?;
    println!(
        "the daemon serves no MCP now; `rho daemon service off` also stops keeping Rho running"
    );
    Ok(())
}
