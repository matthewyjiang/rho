//! `rho daemon bridge setup`, `pair` and `remove`, and `rho daemon service on`
//! and `off`: they set the bridge up with
//! [`daemon_http::setup`](rho_daemon::app::daemon_http::setup) and say what they
//! did. Setup prints a pairing string ([`rho_protocol::Pairing`]) once. Pair,
//! deprecated for `rho machines pair`, prints a string for another device,
//! under a token of its own. Remove undoes setup. The service is the one that
//! keeps the daemon running, alone.
//!
//! Re-running setup converges, though the named token is rotated, since only its
//! hash is kept and a pairing string cannot be shown twice.

use std::{net::SocketAddr, path::PathBuf};

use anyhow::Context as _;
use rho_protocol::{BridgeUrl, Pairing};
use rho_providers::credentials::CredentialStoreBackend;

use rho_daemon::app::{
    daemon_http::{
        bridge_store, device_pair,
        self_check::{self, Check},
        server::RECHECK_INTERVAL,
        setup::{
            address_gone, bridge_service, keep_running, keep_running_after_logout, keyring_warning,
            pair_with, plan, service_text, stop_bridge, store_to_name, turn_on, InstallFailed,
            Listen, Plan,
        },
        setup_overlay::find_overlay,
        setup_service::{self, Installed, PairWith},
        tokens::DaemonTokenSet,
    },
    daemon_listen::record::{ListenRecord, Serves},
    http_guard::validate_name,
    mcp_server::token_store,
};
use rho_daemon_link::daemon::{
    find_services, DaemonPaths, ServiceFiles, ServiceManager, LAUNCHD_LABEL, SYSTEMD_UNIT,
};
use rho_sessions::app::config_repository::ConfigRepository;

/// `rho daemon bridge setup`.
pub(crate) async fn setup(
    token: &str,
    http: Option<SocketAddr>,
    url: Option<&str>,
    allow_host: &[String],
    config: Option<PathBuf>,
) -> anyhow::Result<()> {
    let (service, home) = bridge_service()?;
    validate_name("token", token)?;
    let listen = Listen::of(http, url)?;
    let overlay = if listen.wants_overlay() {
        Some(find_overlay().await)
    } else {
        None
    };
    let plan = plan(listen, overlay, allow_host)?;
    let store = ConfigRepository::new(config).open_credential_store()?;
    if let Some(warning) = keyring_warning(&service)? {
        eprintln!("{warning}");
    }
    let named = store_to_name(Some(store)).await?;
    let serving = turn_on(&service, &home, &plan, named).await?;
    if let Some(note) = keep_running_after_logout(&service).note() {
        eprintln!("{note}");
    }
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
    let bridge = accepting(serving, store, "rho daemon bridge setup").context(
        "the bridge is on, but nothing was paired; `rho daemon bridge remove` turns it off",
    )?;
    issue_pairing(&bridge, &plan.url, token)?;
    eprintln!(
        "the daemon serves {}, and {} keeps it running; paste the line above in Rho UI. It holds token {:?} and is shown only this once: running setup again replaces it. Pair more devices with `rho machines pair`.",
        plan.url, service.unit, token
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
/// refused when it reads another, naming `again`, the command to run with
/// that one.
fn accepting(
    serving: self_check::Serving,
    store: CredentialStoreBackend,
    again: &str,
) -> anyhow::Result<Accepting> {
    if serving.backend != store {
        anyhow::bail!(
            "the bridge on this rho home (pid {}) reads its tokens from the {} credential store, not the {} store this command uses; if you changed the store since it started, restart it (`rho daemon restart` if the daemon serves it), else run `{again}` with the RHO_CREDENTIAL_STORE and --config it was set up with",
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
        Pairing::new(url.clone(), token, device_pair::machine_name())
    );
    Ok(())
}

/// `rho daemon bridge pair`: pairs device `name` with the bridge setup
/// installed, leaving the service as it is. Deprecated: it says so on
/// stderr, leaving stdout to the pairing string scripts read.
// NEXT_MAJOR(cli): remove rho daemon bridge pair; rho machines pair replaces it.
pub(crate) async fn pair(name: &str, config: Option<PathBuf>) -> anyhow::Result<()> {
    validate_name("token", name)?;
    eprintln!(
        "`rho daemon bridge pair` is deprecated and goes away in the next major release: `rho machines pair --name {name}` replaces it, with a one-time code instead of a long-lived token (scripts add --json)"
    );
    let (service, _home) = bridge_service()?;
    let target = pair_with(&service)?;
    // A token rotated for a bridge that is down, or would refuse it, cuts
    // its device off for nothing.
    let rho_home = DaemonPaths::of_this_process()?.home;
    let serving = match self_check::check(&rho_home, target.listen).await? {
        Check::Serving(serving) => serving,
        Check::AddressGone => anyhow::bail!("{}", address_gone(target.listen)),
        Check::NotServing => anyhow::bail!(
            "no bridge on this rho home serves on {}; turn it on with `rho daemon service on`, or see `rho daemon status`",
            target.listen
        ),
    };
    let store = ConfigRepository::new(config).open_credential_store()?;
    let bridge = accepting(serving, store, "rho daemon bridge pair")?;
    issue_pairing(&bridge, &target.url, name)?;
    eprintln!(
        "paired {name:?} with the bridge at {}; paste the line above in Rho UI on that device. It is shown only this once: running pair again with this name replaces it.",
        target.url
    );
    if let Some(warning) = bridge.unreached {
        eprintln!("{warning}");
    }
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

/// What to say of an MCP server that runs as a service of its own, which a
/// person saved: rho leaves it alone.
pub(crate) fn mcp_service_note() -> Option<String> {
    let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let services = find_services(&rho_other_agents::paths::home_dir()?, xdg_config_home);
    let mut services = services.into_iter();
    let service = services.find(|service| [SYSTEMD_UNIT, LAUNCHD_LABEL].contains(&service.unit))?;
    let (unit, file) = (service.unit, service.definition.display());
    let stop = if service.manager == ServiceManager::Launchd {
        format!("launchctl bootout gui/$(id -u)/{unit}")
    } else {
        format!("systemctl --user disable --now {unit}")
    };
    Some(format!(
        "{unit} runs an MCP server of its own, which Rho does itself now. Look up the options of its `rho mcp serve` in {file}, remove it with `{stop}; rm '{file}'`, then run `rho mcp setup` with those options"
    ))
}

/// `rho daemon bridge remove`: has the daemon serve no bridge, deletes the
/// bridge's own service, or the one that keeps Rho running once Rho listens
/// for nothing else, and revokes `token`. What is already gone is no error.
pub(crate) fn remove(token: &str, config: Option<PathBuf>) -> anyhow::Result<()> {
    let (service, _home) = bridge_service()?;
    ConfigRepository::new(config).open_credential_store()?;
    let state_dir = DaemonPaths::of_this_process()?.state_dir;
    let installed = Installed::of(&service)?;
    let mut removes = matches!(installed, Installed::Bridge(_));
    if installed == Installed::ByHand {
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
    if removes {
        remove_service(&service, &installed)?;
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
