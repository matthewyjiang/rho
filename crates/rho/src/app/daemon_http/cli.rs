//! `rho daemon serve`, `rho daemon token` and `rho daemon bridge`: the CLI
//! over the HTTP WebSocket bridge, its bearer tokens, and its setup.

use anyhow::Context as _;
use rho_protocol::ClientEnvironment;

use super::{
    bridge::CUT_OFF_DRAIN,
    bridge_store,
    server::{serve_http, HttpOptions, RECHECK_INTERVAL},
    tokens::DaemonTokenSet,
};
use crate::{
    app::{
        config_repository::ConfigRepository, http_upgrade, mcp_server::token_store,
        shutdown_signal::ShutdownSignals,
    },
    cli::{Cli, DaemonBridgeCommand, DaemonServeArgs, DaemonTokenCommand},
    credential_store::UntrackedCredentialStore,
    daemon::{started_path, DaemonPaths, Executable, RunFrom},
};

/// `rho daemon serve --http`: exposes the local daemon over HTTP WebSockets.
/// Stops on SIGINT or SIGTERM (Ctrl+C on Windows), never on the daemon's own
/// stop requests, so stopping either leaves the other running.
pub(crate) async fn serve(args: &DaemonServeArgs, cli: &Cli) -> anyhow::Result<()> {
    let paths = DaemonPaths::of_this_process()?;
    paths.prepare_state_dir()?;
    // The installed rho, and the file this server watches for upgrades.
    let (installed, executable) = match &args.copy_of {
        Some(installed) => (installed.clone(), Ok(Executable::at(installed.clone()))),
        None => {
            let installed = std::env::current_exe().context("could not find the rho executable")?;
            match RunFrom::of(&installed) {
                // A Scoop install's bridge runs from a copy, as its daemon
                // does, so it never keeps `scoop update` from replacing rho.
                // Before `take_over`, so the copy takes over what an upgrade
                // handed this process. Returns only if the move failed.
                RunFrom::Copy => {
                    let watched = started_path().unwrap_or_else(|_| installed.clone());
                    let error = http_upgrade::move_to_copy(
                        "rho daemon serve",
                        &installed,
                        &watched,
                        &paths.bridge_copies_dir(),
                        std::env::args_os().skip(1),
                    );
                    eprintln!(
                        "rho daemon serve: {error:#}; running from {}, which keeps Scoop from updating rho until the bridge restarts",
                        installed.display()
                    );
                }
                RunFrom::Installed => {}
            }
            (installed, Executable::of_this_process())
        }
    };
    // Taken before anything this process starts could inherit it.
    let inherited_listener = http_upgrade::take_over(args.listener_fd, args.predecessor).await?;
    let store = ConfigRepository::new(cli.config.clone()).open_credential_store()?;
    // Before the first connection, so the daemon never pairs or revokes a
    // device in another store. A bridge that then fails to listen leaves a
    // record only where no running bridge had one, and its pid stops
    // running, so it names no store.
    let bridge = bridge_store::Recording {
        pid: std::process::id(),
        predecessor: args.predecessor,
    };
    bridge_store::record(&paths.state_dir, store, bridge)?;
    let mut signals = ShutdownSignals::install()?;
    let upgrade = executable
        .inspect_err(|error| {
            eprintln!("rho daemon serve: could not find the server's executable; it will not upgrade in place: {error}");
        })
        .ok()
        .map(|executable| {
            http_upgrade::Upgrade::new(
                "rho daemon serve",
                executable,
                std::env::args_os().skip(1),
            )
        });
    serve_http(
        HttpOptions {
            address: args.http,
            allowed_hosts: args.allow_host.clone(),
            allowed_origins: args.allow_origin.clone(),
            inherited_listener,
            upgrade,
            installed,
        },
        ClientEnvironment::of_this_process(),
        async move {
            match signals.recv().await {
                Ok(signal) => eprintln!("rho daemon serve: stopping on {signal}"),
                Err(error) => {
                    eprintln!("rho daemon serve: stopping; could not wait for a signal: {error}")
                }
            }
        },
    )
    .await
}

/// Why `rho daemon bridge` refuses on an OS without systemd or launchd.
pub(super) const NO_SERVICE_MANAGER: &str = "rho daemon bridge installs a systemd or launchd service, which this OS has neither of; run the bridge as a service by hand: https://matthewyjiang.github.io/rho/bridge#by-hand";

/// `rho daemon bridge`: sets this machine up for the bridge, or undoes it.
pub(crate) async fn bridge(command: &DaemonBridgeCommand, cli: &Cli) -> anyhow::Result<()> {
    #[cfg(unix)]
    match command {
        DaemonBridgeCommand::Setup(args) => super::setup::setup(args, cli).await,
        DaemonBridgeCommand::Pair { name } => super::setup::pair(name, cli).await,
        DaemonBridgeCommand::Remove { token } => super::setup::remove(token, cli),
    }
    #[cfg(not(unix))]
    {
        let _ = (command, cli);
        anyhow::bail!("{NO_SERVICE_MANAGER}")
    }
}

/// `rho daemon token`: manages bearer tokens for `rho daemon serve --http`.
pub(crate) fn token(command: &DaemonTokenCommand, cli: &Cli) -> anyhow::Result<()> {
    ConfigRepository::new(cli.config.clone()).open_credential_store()?;
    match command {
        DaemonTokenCommand::Rotate { name } => {
            let secret = token_store::update(|tokens: &mut DaemonTokenSet| tokens.rotate(name))?;
            // The secret alone on stdout, so a script can capture it.
            println!("{}", secret.secret());
            eprintln!(
                "saved daemon token {name:?}; this is the only time its secret is shown. Send it as `Authorization: Bearer <secret>`. A running `rho daemon serve --http` closes connections that use its old secret within {} s.",
                (RECHECK_INTERVAL + CUT_OFF_DRAIN).as_secs()
            );
        }
        DaemonTokenCommand::List { json } => {
            let tokens = DaemonTokenSet::load(&UntrackedCredentialStore)?;
            if *json {
                let names: Vec<_> = tokens
                    .tokens
                    .iter()
                    .map(|token| serde_json::json!({ "name": token.name }))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&names)?);
            } else if tokens.tokens.is_empty() {
                println!("no daemon HTTP tokens; create one with `rho daemon token rotate`");
            } else {
                for token in &tokens.tokens {
                    println!("{}", token.name);
                }
            }
        }
        DaemonTokenCommand::Revoke { name } => {
            token_store::update(|tokens: &mut DaemonTokenSet| {
                if !tokens.revoke(name) {
                    anyhow::bail!("no daemon HTTP token named {name:?}");
                }
                Ok(())
            })?;
            println!(
                "revoked daemon token {name:?}; a running `rho daemon serve --http` closes its open connections within {} s",
                (RECHECK_INTERVAL + CUT_OFF_DRAIN).as_secs()
            );
        }
    }
    Ok(())
}
