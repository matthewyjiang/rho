//! `rho daemon bridge setup`, `pair` and `remove`: the one-time setup of a
//! machine rho-ui reaches over the WebSocket bridge. Setup has the daemon
//! serve the bridge itself and keeps it running across reboots
//! ([`setup_daemon`]), and prints a pairing string ([`rho_protocol::Pairing`]) once. Pair,
//! deprecated for `rho machines pair`, prints one for another device, under
//! a token of its own, from where setup recorded clients reach the bridge.
//! Remove undoes setup.
//!
//! Where the bridge listens ([`Listen`]):
//! - by default, on this machine's Tailscale or NetBird address, port
//!   [`DEFAULT_PORT`], allowing the overlay's DNS names as `Host`;
//! - `--http` names the address itself, which must be loopback or private;
//! - `--url wss://…` pairs through a TLS proxy in front of a loopback bind,
//!   the only way a public address is reached (`ws://` would carry the token
//!   over the internet in the clear).
//!
//! Where an earlier rho left `rho daemon serve --http` running as a service of
//! its own, the bridge stays that service's, which this module writes.
//!
//! Re-running setup converges: the service is rewritten and restarted only
//! when what it runs changed, and the named token is rotated, since only its
//! hash is kept and a pairing string cannot be shown twice.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use rho_protocol::{BridgeUrl, Pairing};
use rho_providers::credentials::{CredentialStore, CredentialStoreBackend};

use super::{
    bridge_store,
    cli::NO_SERVICE_MANAGER,
    firewall,
    self_check::{self, Check, PROBE_TIMEOUT},
    server::{ws_url, RECHECK_INTERVAL},
    setup_daemon,
    setup_overlay::{find_overlay, Overlay},
    setup_service::{self, Installed, PairWith, ServiceSpec},
    tokens::DaemonTokenSet,
};
use crate::{
    app::{
        config_repository::ConfigRepository,
        http_guard::{is_private, validate_name, AllowedHost},
        mcp_server::token_store,
        old_servers::Unmoved,
        token_stores::TokenStores,
    },
    cli::{BridgeSetupArgs, Cli},
    credential_store::UntrackedCredentialStore,
    daemon::{ServiceFiles, ServiceManager},
};

/// The bridge's port when setup picks its address: the one `docs/daemon.md`
/// gives the bridge, beside `rho mcp serve --http`'s 8765.
pub(super) const DEFAULT_PORT: u16 = 8766;

/// The port new addresses are opened on: [`DEFAULT_PORT`], but in a debug
/// build only what `RHO_TEST_LISTEN_PORT` says, so no test opens a port on
/// the network of whoever runs it.
pub(crate) fn listen_port() -> anyhow::Result<u16> {
    #[cfg(debug_assertions)]
    {
        let set = std::env::var("RHO_TEST_LISTEN_PORT").context(
            "a debug build accepts connections only on the port RHO_TEST_LISTEN_PORT names",
        )?;
        set.parse().context("RHO_TEST_LISTEN_PORT")
    }
    #[cfg(not(debug_assertions))]
    Ok(DEFAULT_PORT)
}

/// Whether this rho may open a port nobody named: [`listen_port`] has one.
pub(crate) fn may_open_ports() -> bool {
    !cfg!(debug_assertions) || std::env::var_os("RHO_TEST_LISTEN_PORT").is_some()
}

/// Where the bridge listens, as the flags ask, before any overlay is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Listen {
    /// On this port of this machine's overlay address, which setup finds.
    Overlay { port: u16 },
    /// On this loopback or private address, paired as `ws://` to it.
    Address(SocketAddr),
    /// On this loopback address, behind a TLS proxy at `url`, whose `host`
    /// is allowed.
    Proxy {
        url: BridgeUrl,
        host: String,
        listen: SocketAddr,
    },
}

impl Listen {
    /// Reads the flags, refusing what would carry the token over the
    /// internet in the clear or leave a proxy nothing to reach. Without
    /// `--http` the bridge gets the port `default_port` ([`listen_port`]).
    pub(super) fn of(
        args: &BridgeSetupArgs,
        default_port: impl FnOnce() -> anyhow::Result<u16>,
    ) -> anyhow::Result<Self> {
        match (&args.url, args.http) {
            (Some(url), http) => {
                let url: BridgeUrl = url.parse().context("--url")?;
                if !url.is_secure() {
                    anyhow::bail!(
                        "--url {url} must be wss://: a bridge reached through a proxy carries its token over TLS; for an overlay or LAN address use --http"
                    );
                }
                let host = url::Url::parse(url.as_str())?
                    .host_str()
                    .map(|host| host.trim_matches(['[', ']']).to_owned())
                    .context("--url has no host")?;
                let listen = match http {
                    Some(listen) => listen,
                    None => SocketAddr::from((Ipv4Addr::LOCALHOST, default_port()?)),
                };
                if !listen.ip().is_loopback() {
                    anyhow::bail!(
                        "--http {listen} with --url: bind loopback, such as 127.0.0.1:{DEFAULT_PORT}, for the proxy to reach"
                    );
                }
                Ok(Self::Proxy { url, host, listen })
            }
            (None, Some(listen)) if !is_private(listen.ip()) => anyhow::bail!(
                "--http {listen} is not a loopback or private address: a public address needs TLS, so bind 127.0.0.1:{DEFAULT_PORT} behind a TLS proxy and pass its address as --url wss://…"
            ),
            (None, Some(listen)) => Ok(Self::Address(listen)),
            (None, None) => Ok(Self::Overlay {
                port: default_port()?,
            }),
        }
    }

    /// Whether [`plan_on`] reads the overlay: for its address, or for the
    /// names of an address that may be the overlay's.
    pub(super) fn wants_overlay(&self) -> bool {
        match self {
            Self::Overlay { .. } => true,
            Self::Address(listen) => !listen.ip().is_loopback(),
            Self::Proxy { .. } => false,
        }
    }
}

/// Where the bridge listens and how clients reach it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub(super) listen: SocketAddr,
    pub(super) allow_hosts: Vec<String>,
    pub(super) url: BridgeUrl,
}

/// Decides where the bridge listens, asking for this machine's overlay
/// where `listen` wants it.
pub(super) async fn plan(listen: Listen, extra_hosts: &[String]) -> anyhow::Result<Plan> {
    let overlay = if listen.wants_overlay() {
        Some(find_overlay().await)
    } else {
        None
    };
    plan_on(listen, overlay, extra_hosts)
}

/// [`plan`]. `overlay` is what finding this
/// machine's overlay gave, present exactly when `listen` wants it, and
/// `extra_hosts` are `--allow-host`'s.
fn plan_on(
    listen: Listen,
    overlay: Option<Result<Overlay, String>>,
    extra_hosts: &[String],
) -> anyhow::Result<Plan> {
    let (listen, mut allow_hosts, url) = match listen {
        Listen::Proxy { url, host, listen } => (listen, vec![host], url),
        Listen::Address(listen) => {
            let names = overlay
                .and_then(Result::ok)
                .filter(|found| IpAddr::V4(found.ip) == listen.ip())
                .map(|found| found.names())
                .unwrap_or_default();
            (listen, names, ws_url(listen)?)
        }
        Listen::Overlay { port } => {
            let found = overlay
                .unwrap_or_else(|| Err("not asked".to_owned()))
                .map_err(|why| {
                    anyhow::anyhow!(
                        "found no Tailscale or NetBird address for the bridge ({why}); pass --http with this machine's private address, such as 192.168.1.20:{DEFAULT_PORT}, or --url wss://… for a TLS proxy"
                    )
                })?;
            let listen = SocketAddr::from((found.ip, port));
            (listen, found.names(), ws_url(listen)?)
        }
    };
    for host in extra_hosts {
        if !allow_hosts.contains(host) {
            allow_hosts.push(host.clone());
        }
    }
    for host in &allow_hosts {
        AllowedHost::parse(host)?;
    }
    Ok(Plan {
        listen,
        allow_hosts,
        url,
    })
}

/// The service arguments that run the bridge as `plan` says.
pub(super) fn serve_args(plan: &Plan) -> Vec<String> {
    let mut args = vec![
        "daemon".to_owned(),
        "serve".to_owned(),
        "--http".to_owned(),
        plan.listen.to_string(),
    ];
    for host in &plan.allow_hosts {
        args.extend(["--allow-host".to_owned(), host.clone()]);
    }
    args
}

/// The service manager setup installs the bridge under on this OS.
fn this_manager() -> anyhow::Result<ServiceManager> {
    if cfg!(target_os = "linux") {
        Ok(ServiceManager::Systemd)
    } else if cfg!(target_os = "macos") {
        Ok(ServiceManager::Launchd)
    } else if cfg!(windows) {
        Ok(ServiceManager::TaskScheduler)
    } else {
        anyhow::bail!("{NO_SERVICE_MANAGER}")
    }
}

/// The variables the service runs with: this process's `PATH`, the shell's
/// for setup and the daemon's for `rho/mesh/listen`, which the daemon's own
/// lookups and the sessions of clients that send no environment look tools
/// up on (rho-ui and rho-mobile send the machine's login environment), and
/// which rho home and credential store it serves. A scheduled task runs
/// with the user's own environment, `PATH` included, so on Windows it
/// needs only the other two.
fn service_environment() -> Vec<(String, String)> {
    let path = (!cfg!(windows)).then_some("PATH");
    path.into_iter()
        .chain(["RHO_HOME", "RHO_CREDENTIAL_STORE"])
        .filter_map(|name| Some((name.to_owned(), std::env::var(name).ok()?)))
        .collect()
}

/// The bridge's service on this OS, saved or not, and the home it is in.
pub(super) fn bridge_service() -> anyhow::Result<(ServiceFiles, PathBuf)> {
    let manager = this_manager()?;
    let home = crate::paths::home_dir().context("could not determine the home directory")?;
    let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let service = ServiceFiles::daemon_http(manager, &home, xdg_config_home.as_deref());
    Ok((service, home))
}

/// The bridge an earlier `rho daemon bridge setup`, or a person, gave a
/// service of its own under the name setup uses.
pub(crate) struct SetUp {
    pub(super) service: ServiceFiles,
    /// The home the service is in.
    pub(super) home: PathBuf,
    pub(super) installed: Installed,
}

/// Has rho take the place of the bridge's service only once what this returns
/// drops. `None` where there can be none.
async fn keep_from_moving() -> anyhow::Result<Option<Unmoved>> {
    if this_manager().is_err() {
        return Ok(None);
    }
    let paths = crate::daemon::DaemonPaths::of_this_process()?;
    let (service, _) = bridge_service()?;
    Unmoved::of(&paths, &service.unit).await.map(Some)
}

/// The bridge with a service of its own; `None` where there is none, as on
/// an OS without a service manager.
pub(crate) fn set_up() -> anyhow::Result<Option<SetUp>> {
    if this_manager().is_err() {
        return Ok(None);
    }
    let (service, home) = bridge_service()?;
    let installed = Installed::of(&service)?;
    Ok(installed.map(|installed| SetUp {
        service,
        home,
        installed,
    }))
}

/// What runs the bridge as `plan` says, reading `config`, the `--config`
/// its setup was given, for the same credential store.
pub(super) fn service_spec(plan: &Plan, config: Option<&Path>) -> anyhow::Result<ServiceSpec> {
    let config = match config {
        Some(path) => vec![
            "--config".to_owned(),
            std::path::absolute(path)?
                .to_str()
                .context("--config is not UTF-8")?
                .to_owned(),
        ],
        None => Vec::new(),
    };
    Ok(ServiceSpec {
        program: crate::daemon_service::installed_rho()?,
        args: config.into_iter().chain(serve_args(plan)).collect(),
        environment: service_environment(),
        pair_with: PairWith {
            url: plan.url.clone(),
            listen: plan.listen,
        },
    })
}

/// Whether the bridge keeps running after logout and starts at boot.
pub(super) enum Linger {
    /// It does, as it did, or its service manager needs nothing: launchd,
    /// or Task Scheduler, whose task starts it at login, as the docs say.
    On,
    /// This call turned systemd linger on for the user.
    TurnedOn,
    /// systemd linger is off and could not be turned on: why.
    Off(std::io::Error),
}

impl Linger {
    /// What to tell the person, if anything.
    pub(super) fn note(&self) -> Option<String> {
        match self {
            Self::On => None,
            Self::TurnedOn => Some(
                "turned on systemd linger for this user, so the bridge starts at boot and keeps running after logout".to_owned(),
            ),
            Self::Off(error) => Some(format!(
                "could not turn on systemd linger, so the bridge stops when you log out and waits for a login after a reboot: {error}; run `sudo loginctl enable-linger $USER`"
            )),
        }
    }
}

/// Has systemd keep `service` running after logout and start it at boot
/// (linger), as it must to answer other machines and devices. Blocking.
pub(super) fn keep_running_after_logout(service: &ServiceFiles) -> Linger {
    match service.manager {
        ServiceManager::Launchd | ServiceManager::TaskScheduler => Linger::On,
        ServiceManager::Systemd => match crate::daemon::keep_user_services_running() {
            Ok(true) => Linger::On,
            Ok(false) => Linger::TurnedOn,
            Err(error) => Linger::Off(error),
        },
    }
}

/// Why the bridge's tokens may be unreadable after a reboot, when they are
/// in the OS keyring under systemd: the Secret Service's login keyring
/// stays locked until a desktop login, and the bridge reads its tokens per
/// connection.
pub(super) fn keyring_warning(manager: ServiceManager) -> anyhow::Result<Option<&'static str>> {
    Ok((manager == ServiceManager::Systemd
        && crate::credential_store::configured_backend()? == CredentialStoreBackend::Os)
        .then_some(
            "the bridge's tokens are in the OS keyring, which stays locked after a reboot until you log in to the desktop; for a bridge that answers from boot, run `rho credential-store set file` and set it up again",
        ))
}

/// `rho daemon bridge setup`: a bridge with a service of its own is set up
/// again as it was, and any other is the daemon's ([`setup_daemon`]).
// NEXT_MAJOR(cli): remove rho daemon bridge setup and remove, and with them
// the bridge's own service; rho machines pair replaces them.
pub(crate) async fn setup(args: &BridgeSetupArgs, cli: &Cli) -> anyhow::Result<()> {
    validate_name("token", &args.token)?;
    let unmoved = keep_from_moving().await?;
    let reinstalled = match reinstall(args, cli).await {
        Ok(Some(reinstalled)) => reinstalled,
        Ok(None) => return setup_daemon::setup(args, cli, unmoved).await,
        Err(error) => {
            if let Some(unmoved) = unmoved {
                unmoved.put_back().await;
            }
            return Err(error);
        }
    };
    let Reinstalled {
        service,
        home,
        plan,
        store,
        spec,
    } = reinstalled;
    if let Some(unmoved) = unmoved {
        unmoved.changed(/*still_at*/ None)?;
    }
    if let Some(note) = keep_running_after_logout(&service).note() {
        eprintln!("{note}");
    }
    let rho_home = crate::daemon::DaemonPaths::of_this_process()?.home;
    let serving = match self_check::wait_serving(&rho_home, plan.listen).await? {
        Check::Serving(serving) => serving,
        Check::AddressGone => anyhow::bail!("{}", address_gone(plan.listen)),
        Check::NotServing => anyhow::bail!(
            "no bridge on this rho home served on {} within PROBE_TIMEOUT ({PROBE_TIMEOUT:?}). See {}; a bridge set up with another RHO_HOME records itself there, so run setup with the same",
            plan.listen,
            setup_service::log_location(&service, &home)
        ),
    };
    // Once it serves, as the program it runs and whatever Windows' prompt
    // made of it are what the firewall's rules name.
    let program = || Some(spec.program.clone());
    if let Some(warning) = firewall::warning(plan.listen, program, || Some(serving.pid)).await {
        eprintln!("{warning}");
    }
    let bridge = accepting(serving, store, &service, "rho daemon bridge setup")?;
    issue_pairing(&UntrackedCredentialStore, &spec.pair_with.url, &args.token)?;
    eprintln!(
        "the bridge serves {} as {}; paste the line above in Rho UI. It holds token {:?} and is shown only this once: running setup again replaces it. Pair more devices with `rho machines pair`.",
        plan.url, service.unit, args.token
    );
    // What to check, once the string is out.
    if let Some(warning) = bridge.unreached {
        eprintln!("{warning}");
    }
    Ok(())
}

/// A bridge's service of its own, set up again.
struct Reinstalled {
    service: ServiceFiles,
    home: PathBuf,
    plan: Plan,
    store: CredentialStoreBackend,
    spec: ServiceSpec,
}

/// Has the service the bridge has of its own run it as `args` say; `None`
/// where it has none.
async fn reinstall(args: &BridgeSetupArgs, cli: &Cli) -> anyhow::Result<Option<Reinstalled>> {
    let Some(SetUp { service, home, .. }) = set_up()? else {
        return Ok(None);
    };
    let plan = plan(Listen::of(args, listen_port)?, &args.allow_host).await?;
    let store = ConfigRepository::new(cli.config.clone()).open_credential_store()?;
    if let Some(warning) = keyring_warning(service.manager)? {
        eprintln!("{warning}");
    }
    // The service reads the config this command did, for the same store.
    let spec = service_spec(&plan, cli.config.as_deref())?;
    let text = setup_service::render(&service, &spec, &home)?;
    install(&service, &text, plan.listen)?;
    Ok(Some(Reinstalled {
        service,
        home,
        plan,
        store,
        spec,
    }))
}

/// Why no bridge can serve on `listen`.
pub(super) fn address_gone(listen: SocketAddr) -> String {
    format!(
        "this machine no longer has {}, where the bridge listens, as when its Tailscale or NetBird is disconnected or gave it another address; reconnect it, or set the bridge up again with `rho daemon bridge setup`",
        listen.ip()
    )
}

/// A bridge that serves and reads its tokens from the store this command
/// puts a token in, so it accepts that token ([`accepting`]).
struct Accepting {
    /// Why this machine could not connect to it, when it could not.
    unreached: Option<self_check::Unreached>,
}

/// The bridge that is `serving`, when it reads its tokens from `store`;
/// refused when it reads another, naming `service`'s restart, which has it
/// read the store set now, and `again`, the command to run otherwise.
fn accepting(
    serving: self_check::Serving,
    store: CredentialStoreBackend,
    service: &ServiceFiles,
    again: &str,
) -> anyhow::Result<Accepting> {
    if serving.backend != store {
        anyhow::bail!(
            "the bridge on this rho home (pid {}) reads its tokens from the {} credential store, not the {} store this command uses; if you changed the store since it started, restart it with {}, else run `{again}` with the RHO_CREDENTIAL_STORE and --config it was set up with",
            serving.pid,
            serving.backend.as_str(),
            store.as_str(),
            setup_service::restart_command(service)
        );
    }
    Ok(Accepting {
        unreached: serving.unreached,
    })
}

/// Gives token `name` a new secret in `store`, which a bridge known to serve
/// reads, and prints its pairing string for that bridge, reached at `url`,
/// alone on stdout so a script can capture it.
pub(super) fn issue_pairing(
    store: &dyn CredentialStore,
    url: &BridgeUrl,
    name: &str,
) -> anyhow::Result<()> {
    let (rotated, token) = token_store::update_in(store, |tokens: &mut DaemonTokenSet| {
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
        Pairing::new(url.clone(), token, super::device_pair::machine_name())
    );
    Ok(())
}

/// `rho daemon bridge pair`: pairs device `name` with the bridge setup
/// installed, leaving the service as it is. Deprecated: it says so on
/// stderr, leaving stdout to the pairing string scripts read.
// NEXT_MAJOR(cli): remove rho daemon bridge pair; rho machines pair replaces it.
pub(crate) async fn pair(name: &str, cli: &Cli) -> anyhow::Result<()> {
    validate_name("token", name)?;
    eprintln!(
        "`rho daemon bridge pair` is deprecated and goes away in the next major release: `rho machines pair --name {name}` replaces it, with a one-time code instead of a long-lived token (scripts add --json)"
    );
    let Some(SetUp {
        service, installed, ..
    }) = set_up()?
    else {
        return setup_daemon::pair(name).await;
    };
    let target = installed.pair_with()?;
    // A token rotated for a bridge that is down, or would refuse it, cuts
    // its device off for nothing.
    let rho_home = crate::daemon::DaemonPaths::of_this_process()?.home;
    let serving = match self_check::check(&rho_home, target.listen).await? {
        Check::Serving(serving) => serving,
        Check::AddressGone => anyhow::bail!("{}", address_gone(target.listen)),
        Check::NotServing => anyhow::bail!(
            "no bridge on this rho home serves on {}; start it with {}",
            target.listen,
            setup_service::start_command(&service)
        ),
    };
    let store = ConfigRepository::new(cli.config.clone()).open_credential_store()?;
    let bridge = accepting(serving, store, &service, "rho daemon bridge pair")?;
    issue_pairing(&UntrackedCredentialStore, &target.url, name)?;
    say_paired(name, &target.url, bridge.unreached);
    Ok(())
}

/// What a person does with the string `rho daemon bridge pair` printed.
pub(super) fn say_paired(name: &str, url: &BridgeUrl, unreached: Option<self_check::Unreached>) {
    eprintln!(
        "paired {name:?} with the bridge at {url}; paste the line above in Rho UI on that device. It is shown only this once: running pair again with this name replaces it."
    );
    if let Some(warning) = unreached {
        eprintln!("{warning}");
    }
}

/// Why [`install`] left the bridge's service as it was, or could not start
/// it.
#[derive(Debug, thiserror::Error)]
pub(super) enum InstallFailed {
    #[error("{} was saved by hand, so setup leaves it alone; move it aside to let setup manage the bridge", .0.display())]
    ByHand(PathBuf),
    #[error("could not listen on {0}; pass --http with a free port")]
    PortTaken(SocketAddr, #[source] std::io::Error),
    /// The service's file could not be read.
    #[error(transparent)]
    Unreadable(anyhow::Error),
    /// The service manager did not take the service, or start it.
    #[error(transparent)]
    NotStarted(anyhow::Error),
}

/// Leaves `service` running `text`. An unchanged definition is only
/// started; a changed one replaces the old once `listen` is known free,
/// and the old one keeps running when it is not, or, under Task Scheduler,
/// when it or a bridge it left running could not be stopped.
pub(super) fn install(
    service: &ServiceFiles,
    text: &str,
    listen: SocketAddr,
) -> Result<(), InstallFailed> {
    let replaced = match Installed::of(service).map_err(InstallFailed::Unreadable)? {
        Some(Installed::ByHand) => return Err(InstallFailed::ByHand(service.definition.clone())),
        Some(Installed::BySetup(installed)) if installed == text => {
            return service
                .start()
                .with_context(|| format!("could not start {}", service.unit))
                .map_err(InstallFailed::NotStarted)
        }
        Some(Installed::BySetup(installed)) => Some(installed),
        None => None,
    };
    if let Some(installed) = &replaced {
        if let Err(error) = stop_bridge(service, Some(installed)) {
            match service.manager {
                // Fail before writing the new definition. Were it written
                // and its registration failed too, a rerun would find the
                // file unchanged and only run the old task, and a bridge
                // left running would serve on unmanaged. Restore the old
                // task; its bridge exits quietly if one already serves.
                ServiceManager::TaskScheduler => {
                    let restored = match service.start() {
                        Ok(()) => "the old one runs again".to_owned(),
                        Err(restore) => format!("nor could the old one start again: {restore}"),
                    };
                    return Err(InstallFailed::NotStarted(anyhow::anyhow!(
                        "could not replace the task {}: {error:#}; {restored}",
                        service.unit
                    )));
                }
                // A unit not loaded, as after a reboot without linger, is
                // none. One still running surfaces as the port taken below,
                // or, on another address, as no bridge serving the new one.
                ServiceManager::Systemd | ServiceManager::Launchd => {
                    tracing::warn!(error = %format!("{error:#}"), "could not stop the old service");
                }
            }
        }
    }
    if let Err(error) = std::net::TcpListener::bind(listen) {
        if replaced.is_some() {
            let _ = service.start();
        }
        return Err(InstallFailed::PortTaken(listen, error));
    }
    service
        .install(text)
        .with_context(|| format!("could not install {}", service.definition.display()))
        .map_err(InstallFailed::NotStarted)
}

/// Stops `service`, and the bridge its manager's stop leaves running where
/// `installed`, the definition setup wrote, has it listen: Task Scheduler
/// ends only the process the task started, not a bridge that took over
/// from it after an update or runs under its `cmd`. Elsewhere the
/// manager's stop ends it. Tries both, and fails with what failed.
fn stop_bridge(service: &ServiceFiles, installed: Option<&str>) -> anyhow::Result<()> {
    let stopped = service
        .stop()
        .with_context(|| format!("could not stop {}", service.unit));
    let ended = match (service.manager, installed) {
        (ServiceManager::Systemd | ServiceManager::Launchd, _) | (_, None) => Ok(()),
        (ServiceManager::TaskScheduler, Some(installed)) => end_left_running(installed),
    };
    match (stopped, ended) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(error), Err(ended)) => Err(anyhow::anyhow!("{error:#}; {ended:#}")),
    }
}

/// Ends each bridge of this rho home recorded as serving where `installed`
/// has it listen, if it runs a bridge's executable: `rho`, or the copy a
/// bridge of a Scoop install runs. A recorded pid the OS gave to another
/// program since is left alone, as is this process.
pub(super) fn end_left_running(installed: &str) -> anyhow::Result<()> {
    let Some(PairWith { listen, .. }) = PairWith::read(installed)? else {
        return Ok(());
    };
    let paths = crate::daemon::DaemonPaths::of_this_process()?;
    let Some(running) = bridge_store::running_on(&paths.home)? else {
        return Ok(());
    };
    let copies = paths.bridge_copies_dir();
    let runs_bridge = |image: &Path| crate::daemon::runs_rho(image, &copies);
    // Never this process: a daemon sets the bridge up for `rho/mesh/listen`.
    // Nor the daemon, which records itself where it listens on the network.
    let daemon = crate::daemon::lock_holder(&paths)
        .record()
        .map(|daemon| daemon.pid);
    let failed: Vec<String> = running
        .listeners_on(listen)
        .filter(|pid| *pid != std::process::id() && Some(*pid) != daemon)
        .filter_map(|pid| {
            crate::daemon::end_process(pid, &runs_bridge)
                .err()
                .map(|error| format!("pid {pid}: {error}"))
        })
        .collect();
    if !failed.is_empty() {
        anyhow::bail!(
            "could not end the bridge on {listen}: {}",
            failed.join("; ")
        );
    }
    Ok(())
}

/// Stops `service`, saved for `rho uninstall` to remove, and the bridge
/// its manager's stop leaves running ([`stop_bridge`]). The manager stops
/// it even when its definition can't be read; only ending a bridge Task
/// Scheduler left running needs it.
pub(crate) fn stop_for_uninstall(service: &ServiceFiles) -> anyhow::Result<()> {
    let installed = Installed::of(service);
    let by_setup = match &installed {
        Ok(Some(Installed::BySetup(text))) => Some(text.as_str()),
        Ok(Some(Installed::ByHand) | None) | Err(_) => None,
    };
    stop_bridge(service, by_setup)?;
    match service.manager {
        ServiceManager::Systemd | ServiceManager::Launchd => Ok(()),
        ServiceManager::TaskScheduler => installed
            .map(drop)
            .context("stopped the task, but a bridge it left running may still run"),
    }
}

/// `rho daemon bridge remove`: stops and deletes the bridge's service, has
/// the daemon no longer serve the bridge, and revokes `token`. What is
/// already gone is no error.
pub(crate) async fn remove(token: &str, cli: &Cli) -> anyhow::Result<()> {
    let own = ConfigRepository::new(cli.config.clone()).open_credential_store()?;
    // While what reads them still says so.
    let stores = TokenStores::of_devices(own)?;
    // Its error waits until the token is gone, as any other.
    let unmoved = keep_from_moving().await;
    let mut removed = false;
    if let Some(set_up) = set_up()? {
        removed = remove_service(&set_up)?;
    }
    // The token goes whether or not that could be done.
    let stopped = setup_daemon::remove().await;
    let forgotten = match unmoved {
        Ok(Some(unmoved)) if stopped.is_ok() => unmoved.changed(/*still_at*/ None),
        Ok(_) => Ok(()),
        Err(error) => Err(error),
    };
    for bridge in stopped.iter().flatten() {
        let mcp = if bridge.mcp_stays {
            "; MCP clients can still connect there"
        } else {
            ""
        };
        println!("removed the bridge on {}{mcp}", bridge.address);
        removed = true;
    }
    let revoked = stores.remove(|tokens: &mut DaemonTokenSet| tokens.revoke(token))?;
    if revoked {
        println!("revoked daemon token {token:?}");
    }
    if !removed && !revoked && stopped.is_ok() {
        println!("no bridge service or daemon token {token:?} to remove");
    }
    // Other devices' tokens are left: a bridge run by hand may use them.
    let left: Vec<String> = DaemonTokenSet::load(&*stores.store()?)?
        .tokens
        .into_iter()
        .map(|token| token.name)
        .collect();
    if !left.is_empty() {
        println!(
            "daemon tokens still valid: {}; unpair each with `rho daemon token revoke <name>`",
            left.join(", ")
        );
    }
    stopped?;
    forgotten
}

/// Stops and deletes the service setup gave the bridge; whether it did. One
/// saved by hand stays.
fn remove_service(set_up: &SetUp) -> anyhow::Result<bool> {
    let service = &set_up.service;
    let installed = match &set_up.installed {
        Installed::ByHand => {
            eprintln!(
                "left {}: it was saved by hand, not by setup",
                service.definition.display()
            );
            return Ok(false);
        }
        Installed::BySetup(installed) => installed,
    };
    if let Err(error) = stop_bridge(service, Some(installed)) {
        eprintln!("{error:#}; stop it yourself");
    }
    service.delete()?;
    if let Err(error) = service.forget() {
        eprintln!(
            "could not have the service manager forget {}: {error}",
            service.unit
        );
    }
    println!("removed {}", service.unit);
    Ok(true)
}

#[cfg(test)]
#[path = "setup_tests.rs"]
mod tests;
