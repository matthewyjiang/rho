//! `rho daemon token` and `rho daemon bridge`: the CLI over the bridge's
//! bearer tokens and its setup.

use crate::cli::{Cli, DaemonBridgeCommand, DaemonTokenCommand};
use rho_daemon::app::{
    daemon_http::{
        bridge::{CUT_OFF_CLOSE, CUT_OFF_DRAIN},
        server::RECHECK_INTERVAL,
        tokens::DaemonTokenSet,
    },
    mcp_server::token_store,
};
use rho_sessions::{
    app::config_repository::ConfigRepository, credential_store::UntrackedCredentialStore,
};

/// `rho daemon bridge`: sets this machine up for the bridge, or undoes it.
pub(crate) async fn bridge(command: &DaemonBridgeCommand, cli: &Cli) -> anyhow::Result<()> {
    match command {
        DaemonBridgeCommand::Setup(args) => super::setup::setup(args, cli.config.clone()).await,
        DaemonBridgeCommand::Remove { token } => super::setup::remove(token, cli.config.clone()),
    }
}

/// `rho daemon token`: manages the bridge's bearer tokens.
pub(crate) fn token(command: &DaemonTokenCommand, cli: &Cli) -> anyhow::Result<()> {
    ConfigRepository::new(cli.config.clone()).open_credential_store()?;
    match command {
        DaemonTokenCommand::Rotate { name } => {
            let secret = token_store::update(|tokens: &mut DaemonTokenSet| tokens.rotate(name))?;
            // The secret alone on stdout, so a script can capture it.
            println!("{}", secret.secret());
            eprintln!(
                "saved daemon token {name:?}; this is the only time its secret is shown. Send it as `Authorization: Bearer <secret>`. A running bridge closes connections that use its old secret within {} s.",
                (RECHECK_INTERVAL + CUT_OFF_DRAIN + CUT_OFF_CLOSE).as_secs()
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
                "revoked daemon token {name:?}; a running bridge closes its open connections within {} s",
                (RECHECK_INTERVAL + CUT_OFF_DRAIN + CUT_OFF_CLOSE).as_secs()
            );
        }
    }
    Ok(())
}
