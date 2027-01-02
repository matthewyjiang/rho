//! The bridge's setup: the one-time setup of a machine rho-ui reaches over the
//! WebSocket bridge. It has the daemon serve the bridge itself
//! (`app::daemon_listen`) and keeps the daemon running with a service that
//! survives reboots ([`setup_service`]), in place of the bridge's own service
//! an earlier setup installed. When the bridge does not come to serve, all is
//! as it was. `rho daemon bridge` and `rho daemon service` run it from a
//! terminal, and `rho/mesh/listen` for a client.
//!
//! Where the bridge listens ([`Listen`]):
//! - by default, on this machine's Tailscale or NetBird address, port
//!   [`DEFAULT_PORT`], allowing the overlay's DNS names as `Host`;
//! - `--http` names the address itself, which must be loopback or private;
//! - `--url wss://…` pairs through a TLS proxy in front of a loopback bind,
//!   the only way a public address is reached (`ws://` would carry the token
//!   over the internet in the clear).

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use rho_protocol::{methods::StatusAnswered, BridgeUrl, ServiceState, StatusParams};
use rho_providers::credentials::CredentialStoreBackend;

use super::{
    bridge_store,
    self_check::{self, Check, PROBE_TIMEOUT},
    server::ws_url,
    setup_overlay::Overlay,
    setup_service::{self, Installed, NoPairWith, PairWith, ServiceSpec},
};
use crate::app::{
    daemon_listen::record::{self, ListenAddress, ListenRecord, Serves},
    http_guard::{is_private, AllowedHost},
};
use rho_daemon_link::{
    daemon::{DaemonPaths, ServiceFiles, ServiceManager},
    version::version_is_newer,
};

/// The bridge's port when setup picks its address: the one `docs/daemon.md`
/// gives the bridge, beside the MCP server's 8765.
pub(crate) const DEFAULT_PORT: u16 = 8766;

/// Where the bridge listens, as the flags ask, before any overlay is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listen {
    /// On this machine's overlay address, which setup finds.
    Overlay,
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
    /// internet in the clear or leave a proxy nothing to reach.
    pub fn of(http: Option<SocketAddr>, url: Option<&str>) -> anyhow::Result<Self> {
        http.map_or(Ok(()), |listen| ensure_port(listen, DEFAULT_PORT))?;
        match (url, http) {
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
                let listen = http.unwrap_or(SocketAddr::from((Ipv4Addr::LOCALHOST, DEFAULT_PORT)));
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
            (None, None) => Ok(Self::Overlay),
        }
    }

    /// Whether [`plan`] reads the overlay: for its address, or for the
    /// names of an address that may be the overlay's.
    pub fn wants_overlay(&self) -> bool {
        match self {
            Self::Overlay => true,
            Self::Address(listen) => !listen.ip().is_loopback(),
            Self::Proxy { .. } => false,
        }
    }
}

/// Refuses port 0: clients keep the address, so it can't be another each time
/// the daemon starts. Suggests `default`.
pub fn ensure_port(listen: SocketAddr, default: u16) -> anyhow::Result<()> {
    anyhow::ensure!(
        listen.port() != 0,
        "--http {listen} does not specify a port; pass an explicit port, such as {}:{default}",
        listen.ip()
    );
    Ok(())
}

/// Where the bridge listens and how clients reach it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub listen: SocketAddr,
    pub allow_hosts: Vec<String>,
    pub allow_origins: Vec<String>,
    pub url: BridgeUrl,
}

/// Decides where the bridge listens. `overlay` is what finding this
/// machine's overlay gave, present exactly when `listen` wants it, and
/// `extra_hosts` are `--allow-host`'s.
pub fn plan(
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
        Listen::Overlay => {
            let found = overlay
                .unwrap_or_else(|| Err("not asked".to_owned()))
                .map_err(|why| {
                    anyhow::anyhow!(
                        "found no Tailscale or NetBird address for the bridge ({why}); pass --http with this machine's private address, such as 192.168.1.20:{DEFAULT_PORT}, or --url wss://… for a TLS proxy"
                    )
                })?;
            let listen = SocketAddr::from((found.ip, DEFAULT_PORT));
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
        allow_origins: Vec::new(),
        url,
    })
}

/// Why `rho daemon bridge` refuses on an OS without systemd, launchd or
/// Task Scheduler.
const NO_SERVICE_MANAGER: &str = "this OS has no supported service manager (systemd, launchd or Task Scheduler); pass --no-service and keep `rho daemon run` running yourself; see https://matthewyjiang.github.io/rho/bridge#by-hand";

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

/// The `rho` the service runs: as this process was started, so a service
/// keeps following a symlink an update moves, rather than the file it
/// pointed to.
pub fn installed_rho() -> anyhow::Result<PathBuf> {
    let started = std::env::args_os().next().map(PathBuf::from);
    // A bare name ran from the PATH, so find it there as the shell did.
    if let Some(found) = started
        .filter(|name| name.components().count() == 1)
        .and_then(|name| which::which(name).ok())
    {
        return Ok(found);
    }
    let running = rho_other_agents::executable::started_path()
        .context("could not find the rho executable")?;
    // A daemon of a Scoop install runs a copy of rho, which no update
    // replaces and a later daemon may delete; the service runs the rho
    // Scoop runs, as setup from a terminal would.
    if let Some(scoop_rho) = crate::update::scoop_rho_of_copy(&running)? {
        return Ok(scoop_rho);
    }
    // A daemon, which `rho/mesh/listen` sets the bridge up from, runs the
    // file its starter resolved; the `rho` on the PATH that is that file,
    // as Homebrew's symlink, is the path an update keeps. A path a person
    // typed, symlink or not, stays as typed.
    if std::fs::canonicalize(&running).is_ok_and(|resolved| resolved == running) {
        if let Some(on_path) = which::which("rho")
            .ok()
            .filter(|on_path| same_file::is_same_file(on_path, &running).unwrap_or(false))
        {
            return Ok(on_path);
        }
    }
    Ok(running)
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

/// The service on this OS, saved or not, and the home it is in.
pub fn bridge_service() -> anyhow::Result<(ServiceFiles, PathBuf)> {
    let manager = this_manager()?;
    let home =
        rho_other_agents::paths::home_dir().context("could not determine the home directory")?;
    let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let service = ServiceFiles::daemon_http(manager, &home, xdg_config_home.as_deref());
    Ok((service, home))
}

/// The text of `service`'s definition: what keeps this `rho`'s daemon running.
pub fn service_text(service: &ServiceFiles, home: &Path) -> anyhow::Result<String> {
    let spec = ServiceSpec {
        program: installed_rho()?,
        environment: service_environment(),
    };
    setup_service::render(service, &spec, home)
}

/// Where clients reach the bridge: as the daemon's record says, or, while it
/// serves none, as the bridge's own `service` from an earlier setup does.
pub fn pair_with(service: &ServiceFiles) -> Result<PairWith, NoPairWith> {
    let record = ListenRecord::load(&DaemonPaths::of_this_process()?.state_dir)?;
    let Some(bridge) = record.serving(Serves::bridge) else {
        return Installed::of(service)?.pair_with();
    };
    let listen = bridge.address;
    let url = match bridge.url {
        Some(url) => url.parse().map_err(anyhow::Error::from)?,
        None => ws_url(listen)?,
    };
    Ok(PairWith { url, listen })
}

/// Whether Rho keeps running after logout and starts at boot.
pub enum Linger {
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
    pub fn note(&self) -> Option<String> {
        match self {
            Self::On => None,
            Self::TurnedOn => Some(
                "turned on systemd linger for this user, so Rho starts at boot and keeps running after logout".to_owned(),
            ),
            Self::Off(error) => Some(format!(
                "could not turn on systemd linger, so Rho stops when you log out and waits for a login after a reboot: {error}; run `sudo loginctl enable-linger $USER`"
            )),
        }
    }
}

/// Has systemd keep `service` running after logout and start it at boot
/// (linger), as it must to answer other machines and devices. Blocking.
pub fn keep_running_after_logout(service: &ServiceFiles) -> Linger {
    match service.manager {
        ServiceManager::Launchd | ServiceManager::TaskScheduler => Linger::On,
        ServiceManager::Systemd => match rho_daemon_link::daemon::keep_user_services_running() {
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
pub fn keyring_warning(service: &ServiceFiles) -> anyhow::Result<Option<&'static str>> {
    Ok((service.manager == ServiceManager::Systemd
        && rho_sessions::credential_store::configured_backend()? == CredentialStoreBackend::Os)
        .then_some(
            "the bridge's tokens are in the OS keyring, which stays locked after a reboot until you log in to the desktop; for a bridge that answers from boot, run `rho credential-store set file` and set it up again",
        ))
}

/// Why no bridge can serve on `listen`.
pub fn address_gone(listen: SocketAddr) -> String {
    format!(
        "this machine no longer has {}, where the bridge listens, as when its Tailscale or NetBird is disconnected or gave it another address; reconnect it, or set the bridge up again with `rho daemon bridge setup`",
        listen.ip()
    )
}

/// The first rho whose daemon follows the record as it changes and reads all
/// that is written in it.
const FOLLOWS: &str = "3.38.0";

/// `store`, if the record must name it as it is not the running daemon's own.
/// Refuses a daemon from before [`FOLLOWS`].
pub async fn store_to_name(
    store: Option<CredentialStoreBackend>,
) -> anyhow::Result<Option<CredentialStoreBackend>> {
    let daemon = rho_daemon_link::daemon_connect::connect().await?;
    let running = daemon.hello.daemon.version;
    anyhow::ensure!(
        !version_is_newer(FOLLOWS, &running),
        "the running daemon is rho {running}; run `rho daemon restart`, which interrupts running turns and then continues them, and then this again"
    );
    let status = daemon.client.request::<StatusAnswered>(&StatusParams {});
    let own =
        rho_sessions::credential_store::wire::backend(status.await?.status.credential_store.store);
    Ok(store.filter(|_| store != own))
}

/// Why [`turn_on`] left the bridge and its service as they were.
#[derive(Debug, thiserror::Error)]
pub enum InstallFailed {
    #[error("{} was saved by hand, so rho leaves it alone; stop and remove it first", .0.display())]
    ByHand(PathBuf),
    #[error("could not listen on {0}; pass --http with a free port")]
    PortTaken(SocketAddr, #[source] std::io::Error),
    #[error("{}", address_gone(*.0))]
    AddressGone(SocketAddr),
    #[error("the daemon did not serve on {0} within PROBE_TIMEOUT ({PROBE_TIMEOUT:?}); see {log}", log = DaemonPaths::shown_log())]
    NotServing(SocketAddr),
    /// Something else failed.
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// Has the running daemon serve the bridge as `plan` says, reading `store`
/// when not its own, and `service` keep it running. The bridge's own service
/// from an earlier setup is stopped first, as it holds the port, and all is put
/// back when the daemon does not come to serve or `service` can't run.
pub async fn turn_on(
    service: &ServiceFiles,
    home: &Path,
    plan: &Plan,
    store: Option<CredentialStoreBackend>,
) -> Result<self_check::Serving, InstallFailed> {
    let paths = DaemonPaths::of_this_process()?;
    let installed = Installed::of(service)?;
    if installed == Installed::ByHand {
        return Err(InstallFailed::ByHand(service.definition.clone()));
    }
    let text = service_text(service, home)?;
    let before = record::read(&paths.state_dir);
    let (stopping, keeping, undoing) = (service.clone(), service.clone(), service.clone());
    let served = async {
        if let Installed::Bridge(bridge) = installed.clone() {
            let stopped = run_blocking(move || stop_bridge(&stopping, Some(&bridge))).await;
            // Another manager fails for one not loaded, and what still runs
            // surfaces as the port taken.
            if service.manager == ServiceManager::TaskScheduler {
                stopped?;
            }
        }
        let serving = serve(&paths, plan, store).await?;
        let kept = run_blocking(move || keep_running(&keeping, &text)).await;
        if installed == Installed::Rho {
            kept.context("the service may be off now; `rho daemon service on` turns it on again")?;
        } else {
            kept?;
        }
        Ok(serving)
    };
    let failed: InstallFailed = match served.await {
        Ok(serving) => return Ok(serving),
        Err(failed) => failed,
    };
    record::write(&paths.state_dir, &before).map_err(anyhow::Error::from)?;
    // The daemon lets go of the address once it follows, which the bridge
    // that had it needs.
    if !matches!(failed, InstallFailed::PortTaken(..)) {
        let held = |_: &u8| std::net::TcpListener::bind(plan.listen).is_err();
        for _ in (0..25).take_while(held) {
            tokio::time::sleep(self_check::PROBE_INTERVAL).await;
        }
    }
    let undone = run_blocking(move || match installed {
        Installed::Bridge(bridge) => keep_running(&undoing, &bridge),
        Installed::Absent => Ok(undoing.delete()?),
        Installed::ByHand | Installed::Rho => Ok(()),
    })
    .await;
    undone.with_context(|| format!("{failed}, and undoing this failed"))?;
    Err(failed)
}

/// [`turn_on`], leaving it to the person to keep the daemon running, as in a
/// container.
pub async fn turn_on_without_service(
    plan: &Plan,
    store: Option<CredentialStoreBackend>,
) -> Result<self_check::Serving, InstallFailed> {
    let paths = DaemonPaths::of_this_process()?;
    let before = record::read(&paths.state_dir);
    let served = serve(&paths, plan, store).await;
    if served.is_err() {
        record::write(&paths.state_dir, &before).map_err(anyhow::Error::from)?;
    }
    served
}

/// Has the daemon serve the bridge, once nothing else holds its port.
async fn serve(
    paths: &DaemonPaths,
    plan: &Plan,
    store: Option<CredentialStoreBackend>,
) -> Result<self_check::Serving, InstallFailed> {
    let listen = plan.listen;
    let mut record = ListenRecord::load(&paths.state_dir)?;
    let listens = |on: &ListenAddress| on.address == listen && on.serves.bridge();
    if !record.addresses.iter().any(listens) {
        std::net::TcpListener::bind(listen)
            .map_err(|error| InstallFailed::PortTaken(listen, error))?;
    }
    let bridge = ListenAddress {
        address: listen,
        serves: Serves::Bridge,
        allowed_hosts: plan.allow_hosts.clone(),
        allowed_origins: plan.allow_origins.clone(),
        environment: None,
        url: (plan.url != ws_url(listen)?).then(|| plan.url.to_string()),
    };
    crate::app::daemon_listen::check(&bridge)?;
    record.replace(Serves::Bridge, Some(bridge), store)?;
    record.save(&paths.state_dir)?;
    match self_check::wait_serving(&paths.home, listen).await? {
        Check::Serving(serving) => Ok(serving),
        Check::AddressGone => Err(InstallFailed::AddressGone(listen)),
        Check::NotServing => Err(InstallFailed::NotServing(listen)),
    }
}

/// Runs `work`, which asks the service manager and waits for it, off the
/// async workers.
pub(crate) async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(work).await?
}

/// Has `service` run `text`, now and from now on. launchd runs what it loaded
/// until told to stop, which fails when it loaded nothing.
pub fn keep_running(service: &ServiceFiles, text: &str) -> anyhow::Result<()> {
    if service.read().is_ok_and(|installed| installed != text) {
        let _ = service.stop();
    }
    service
        .install(text)
        .with_context(|| format!("could not install {}; if this machine has no service manager (such as a container), pass --no-service and keep `rho daemon run` running yourself", service.definition.display()))
}

/// The service that starts the daemon again once it stopped, if one does.
pub fn kept_running_by() -> Option<&'static str> {
    let (service, _home) = bridge_service().ok()?;
    matches!(Installed::of(&service), Ok(Installed::Rho)).then_some(service.unit)
}

/// The state of the service that keeps this process, the daemon, running, for
/// its status: `None` when it can't tell. It reads files only and asks no
/// service manager, as apps ask for the status whenever a session's work
/// changes.
pub(crate) async fn service_state() -> Option<ServiceState> {
    let read = || {
        let (service, home) = bridge_service()?;
        state_of(&service, &home, &DaemonPaths::of_this_process()?.home)
    };
    run_blocking(read).await.ok().flatten()
}

/// The state of `service`, of the user whose home is `home`, for the daemon
/// that serves `rho_home`.
fn state_of(
    service: &ServiceFiles,
    home: &Path,
    rho_home: &Path,
) -> anyhow::Result<Option<ServiceState>> {
    let installed = Installed::of(service)?;
    match installed {
        Installed::ByHand => return Ok(None),
        Installed::Absent => return Ok(Some(ServiceState::Off)),
        Installed::Bridge(_) | Installed::Rho => {}
    }
    let text = service.read()?;
    let served =
        setup_service::rho_home(service.manager, &text).unwrap_or_else(|| home.join(".rho"));
    // The daemon's is canonical, and the service's as a person set it.
    if !same_file::is_same_file(served, rho_home).unwrap_or(false) {
        return Ok(None);
    }
    if matches!(installed, Installed::Bridge(_)) {
        return Ok(Some(ServiceState::EarlierBridge));
    }
    if service.manager == ServiceManager::Systemd && service.enabled_by.is_empty() {
        return Ok(Some(ServiceState::Off));
    }
    let program =
        setup_service::program(service.manager, &text).context("the service names no program")?;
    Ok(Some(if program.exists() {
        ServiceState::On
    } else {
        ServiceState::ProgramGone
    }))
}

/// Stops `service`, and the bridge its manager's stop leaves running where
/// `installed`, the definition setup wrote, has it listen: Task Scheduler
/// ends only the process the task started, not a bridge that took over
/// from it after an update or runs under its `cmd`. Elsewhere the
/// manager's stop ends it. Tries both, and fails with what failed.
pub fn stop_bridge(service: &ServiceFiles, installed: Option<&str>) -> anyhow::Result<()> {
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
fn end_left_running(installed: &str) -> anyhow::Result<()> {
    let Some(PairWith { listen, .. }) = PairWith::read(installed)? else {
        return Ok(());
    };
    let paths = rho_daemon_link::daemon::DaemonPaths::of_this_process()?;
    let Some(running) = bridge_store::running_on(&paths.home)? else {
        return Ok(());
    };
    let copies = paths.bridge_copies_dir();
    let runs_bridge = |image: &Path| {
        image
            .file_stem()
            .is_some_and(|stem| stem.eq_ignore_ascii_case("rho"))
            || crate::update::is_copy(image, &copies)
    };
    // Never this process: a daemon sets the bridge up for `rho/mesh/listen`.
    // Nor the daemon, which records itself where it listens on the network.
    let daemon = rho_daemon_link::daemon::lock_holder(&paths)
        .record()
        .map(|daemon| daemon.pid);
    let failed: Vec<String> = running
        .listeners_on(listen)
        .filter(|pid| *pid != std::process::id() && Some(*pid) != daemon)
        .filter_map(|pid| {
            rho_daemon_link::daemon::end_process(pid, &runs_bridge)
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
pub fn stop_for_uninstall(service: &ServiceFiles) -> anyhow::Result<()> {
    let installed = Installed::of(service);
    let by_rho = installed.as_ref().ok().and_then(Installed::bridge);
    stop_bridge(service, by_rho)?;
    match service.manager {
        ServiceManager::Systemd | ServiceManager::Launchd => Ok(()),
        ServiceManager::TaskScheduler => installed
            .map(drop)
            .context("stopped the task, but a bridge it left running may still run"),
    }
}

#[cfg(test)]
#[path = "setup_tests.rs"]
mod tests;
