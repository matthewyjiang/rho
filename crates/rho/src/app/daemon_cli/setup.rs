//! `rho daemon bridge setup` and `remove`, and `rho daemon service on`
//! and `off`: they set the bridge up with
//! [`daemon_http::setup`](rho_daemon::app::daemon_http::setup) and say what they
//! did. Setup prints a pairing string ([`rho_protocol::TokenPairing`]) once. Remove
//! undoes setup. The service is the one that
//! keeps the daemon running, alone.
//!
//! Re-running setup converges, though the named token is rotated, since only its
//! hash is kept and a pairing string cannot be shown twice.

use std::path::PathBuf;

use anyhow::Context as _;
use rho_protocol::{BridgeUrl, TokenPairing};
use rho_providers::credentials::CredentialStoreBackend;

use crate::{app::removed_servers::mcp_service_note, cli::BridgeSetupArgs};
use rho_daemon::app::{
    daemon_http::{
        bridge_store, device_pair, self_check,
        server::RECHECK_INTERVAL,
        setup::{
            bridge_service, keep_running, keep_running_after_logout, keyring_warning, plan,
            service_text, stop_bridge, store_to_name, turn_on, turn_on_without_service,
            InstallFailed, Listen, Plan,
        },
        setup_overlay::find_overlay,
        setup_service::{self, Installed, PairWith},
        tokens::DaemonTokenSet,
    },
    daemon_listen::record::{ListenRecord, Serves},
    http_guard::validate_name,
    mcp_server::token_store,
};
use rho_daemon_link::daemon::{DaemonPaths, ServiceFiles};
use rho_sessions::app::config_repository::ConfigRepository;

/// What a setup that installed no service says.
pub(crate) const NO_SERVICE: &str =
    "no service was installed, so keep `rho daemon run` running yourself";

/// `rho daemon bridge setup`.
pub(crate) async fn setup(args: &BridgeSetupArgs, config: Option<PathBuf>) -> anyhow::Result<()> {
    let BridgeSetupArgs {
        http,
        url,
        allow_host,
        allow_origin,
        token,
        no_service,
    } = args;
    let service = (!no_service).then(bridge_service).transpose()?;
    validate_name("token", token)?;
    let listen = Listen::of(*http, url.as_deref())?;
    let overlay = if listen.wants_overlay() {
        Some(find_overlay().await)
    } else {
        None
    };
    let mut plan = plan(listen, overlay, allow_host)?;
    plan.allow_origins.clone_from(allow_origin);
    let store = ConfigRepository::new(config).open_credential_store()?;
    let named = store_to_name(Some(store)).await?;
    let (serving, kept) = match &service {
        Some((service, home)) => {
            if let Some(warning) = keyring_warning(service)? {
                eprintln!("{warning}");
            }
            let serving = turn_on(service, home, &plan, named).await?;
            if let Some(note) = keep_running_after_logout(service).note() {
                eprintln!("{note}");
            }
            (serving, format!("{} keeps it running", service.unit))
        }
        None => (
            turn_on_without_service(&plan, named).await?,
            NO_SERVICE.to_owned(),
        ),
    };
    #[cfg(target_os = "macos")]
    if let Some(warning) = rho_daemon::app::daemon_http::macos_firewall::bridge_warning(
        &rho_daemon::app::daemon_http::setup::installed_rho()?,
        plan.listen.ip(),
    )
    .await
    {
        eprintln!("{warning}");
    }
    // Once it serves, as the program it runs and whatever Windows' prompt
    // made of it are what the firewall's rules name.
    #[cfg(windows)]
    if let Some(warning) = rho_daemon::app::daemon_http::windows_firewall::bridge_warning(
        plan.listen,
        Some(serving.pid),
    )
    .await
    {
        eprintln!("{warning}");
    }
    let bridge = accepting(serving, store).context(
        "the bridge is on, but nothing was paired; `rho daemon bridge remove` turns it off",
    )?;
    issue_pairing(&bridge, &plan.url, token)?;
    eprintln!(
        "the daemon serves {}; {kept}. Paste the line above into Rho UI. It contains token {:?} and is shown only once; running setup again replaces it. Pair more devices with `rho machines pair`.",
        plan.url, token
    );
    // What to check, once the string is out.
    if let Some(warning) = bridge.unreached {
        eprintln!("{warning}");
    }
    Ok(())
}

/// A bridge that serves and reads its tokens from the store this command
/// puts a token in, so it accepts that token ([`accepting`]).
struct Accepting {
    /// Why this machine could not connect to it, when it could not.
    unreached: Option<self_check::Unreached>,
}

/// The bridge that is `serving`, when it reads its tokens from `store`;
/// refused when it reads another.
fn accepting(
    serving: self_check::Serving,
    store: CredentialStoreBackend,
) -> anyhow::Result<Accepting> {
    if serving.backend != store {
        anyhow::bail!(
            "the bridge on this rho home (pid {}) reads its tokens from the {} credential store, not the {} store this command uses; if you changed the store since it started, restart it (`rho daemon restart` if the daemon serves it), else run `rho daemon bridge setup` with the RHO_CREDENTIAL_STORE and --config it was set up with",
            serving.pid,
            serving.backend.as_str(),
            store.as_str(),
        );
    }
    Ok(Accepting {
        unreached: serving.unreached,
    })
}

/// Gives token `name` a new secret and prints its pairing string for the
/// bridge, reached at `url`, alone on stdout so a script can capture it.
/// It takes the bridge as [`Accepting`], so nothing is rotated before the
/// bridge is known to accept the new secret.
fn issue_pairing(_accepting: &Accepting, url: &BridgeUrl, name: &str) -> anyhow::Result<()> {
    let (rotated, token) = token_store::update(|tokens: &mut DaemonTokenSet| {
        Ok((tokens.contains(name), tokens.rotate(name)?))
    })?;
    if rotated {
        eprintln!(
            "rotated token {name:?}: the device it paired before stops reaching the bridge within {} s",
            RECHECK_INTERVAL.as_secs()
        );
    }
    println!(
        "{}",
        TokenPairing::new(url.clone(), token, device_pair::machine_name())
    );
    Ok(())
}

/// Stops and deletes `service`, which rho wrote.
fn remove_service(service: &ServiceFiles, installed: &Installed) -> anyhow::Result<()> {
    if let Err(error) = stop_bridge(service, installed.bridge()) {
        eprintln!("{error:#}; stop it yourself");
    }
    service.delete()?;
    if let Err(error) = service.forget() {
        eprintln!(
            "could not have the service manager forget {}: {error}",
            service.unit
        );
    }
    Ok(())
}

pub(crate) enum Service {
    On,
    Off,
}

/// `rho daemon service on` and `off`.
pub(crate) async fn service(desired: Service) -> anyhow::Result<()> {
    let (service, home) = bridge_service()?;
    let installed = Installed::of(&service)?;
    let unit = service.unit;
    match (desired, &installed) {
        (_, Installed::ByHand) => Err(InstallFailed::ByHand(service.definition.clone()))?,
        (Service::On, _) => {
            if let Installed::Bridge(text) = &installed {
                let PairWith { url, listen } = installed.pair_with()?;
                let plan = Plan {
                    listen,
                    allow_hosts: setup_service::allowed_hosts(text),
                    allow_origins: Vec::new(),
                    url,
                };
                // Its tokens' store, whether or not it runs now.
                let ran = bridge_store::recorded(&DaemonPaths::of_this_process()?.state_dir)?;
                let store = store_to_name(ran.map(|bridge| bridge.backend)).await?;
                turn_on(&service, &home, &plan, store).await?;
                println!("the daemon serves the bridge on {listen} now, in place of a process of its own; devices and linked machines connect again by themselves");
            } else {
                keep_running(&service, &service_text(&service, &home)?)?;
            }
            if let Some(note) = keep_running_after_logout(&service).note() {
                eprintln!("{note}");
            }
            println!("{unit} keeps Rho running: it starts the daemon after a reboot, and checks every minute that it runs");
            if let Some(note) = mcp_service_note() {
                eprintln!("{note}");
            }
        }
        (Service::Off, Installed::Bridge(_)) => anyhow::bail!(
            "{unit} runs the bridge an earlier rho set up; `rho daemon bridge remove` removes it"
        ),
        (Service::Off, Installed::Absent) => println!("no service to turn off"),
        (Service::Off, Installed::Rho) => {
            remove_service(&service, &installed)?;
            println!("removed {unit}; a running daemon runs on until `rho daemon stop`, and any rho command starts it again");
        }
    }
    Ok(())
}

/// `rho daemon bridge remove`: has the daemon serve no bridge, deletes the
/// bridge's own service, or the one that keeps Rho running once Rho listens
/// for nothing else, and revokes `token`. What is already gone is no error.
pub(crate) fn remove(token: &str, config: Option<PathBuf>) -> anyhow::Result<()> {
    // None where the OS has no service manager.
    let service = bridge_service().ok().map(|(service, _home)| service);
    ConfigRepository::new(config).open_credential_store()?;
    let state_dir = DaemonPaths::of_this_process()?.state_dir;
    let installed = service
        .as_ref()
        .map_or(Ok(Installed::Absent), Installed::of)?;
    let mut removes = matches!(installed, Installed::Bridge(_));
    if let (Installed::ByHand, Some(service)) = (&installed, &service) {
        eprintln!(
            "left {}: it was saved by hand, not by setup",
            service.definition.display()
        );
    }
    let mut record = ListenRecord::load(&state_dir)?;
    let served = record.serves(Serves::bridge);
    if served {
        record.replace(Serves::Bridge, None, /*credential_store*/ None)?;
        record.save(&state_dir)?;
        println!("the daemon no longer serves the bridge");
        removes |= matches!(installed, Installed::Rho) && record.addresses.is_empty();
    }
    if let (true, Some(service)) = (removes, &service) {
        remove_service(service, &installed)?;
        println!("removed {}", service.unit);
    }
    let (revoked, left) = token_store::update(|tokens: &mut DaemonTokenSet| {
        let revoked = tokens.revoke(token);
        let left: Vec<String> = tokens
            .tokens
            .iter()
            .map(|token| token.name.clone())
            .collect();
        Ok((revoked, left))
    })?;
    if revoked {
        println!("revoked daemon token {token:?}");
    }
    if !removes && !served && !revoked {
        println!("no bridge service or daemon token {token:?} to remove");
    }
    // Other devices' tokens are left: a bridge run by hand may use them.
    if !left.is_empty() {
        println!(
            "daemon tokens still valid: {}; unpair each with `rho daemon token revoke <name>`",
            left.join(", ")
        );
    }
    Ok(())
}
