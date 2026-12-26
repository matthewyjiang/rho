//! rho's own service (`crate::daemon::own_service`) as the daemon and the
//! `rho` commands use it: which rho it runs, turning it on and off, and
//! starting the daemon through it.

use std::{
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::Context as _;
use rho_protocol::{AfterLogout, ServiceStatus};

use crate::{
    daemon::{
        self,
        own_service::{self, Daemon, NoService, OwnService, ServiceState},
        replaced_services, DaemonPaths, Executable, LockHolder,
    },
    installation,
};

/// How long a start through the service waits for its process to take the
/// daemon's lock before rho starts the daemon itself. A tripwire: with a
/// debug build on systemd, 45 starts took 60 to 290 ms until rho answered,
/// the slow ones on a busy machine.
const SERVICE_START_TIMEOUT: Duration = Duration::from_secs(5);

/// Interval between looks at the lock, each an open and a lock attempt.
const LOCK_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// How long a start waits before it asks the manager again. The first ask
/// does nothing where the manager had not yet noticed that the process
/// before exited. Longer than most starts take, and another ask changes nothing.
const ASK_AGAIN_AFTER: Duration = Duration::from_millis(250);

/// The rho the service runs: the installed file this process runs, by the
/// path an update keeps.
fn program() -> anyhow::Result<PathBuf> {
    let running = daemon::started_path().context("could not find the rho executable")?;
    if let Some(scoop_rho) = crate::update::scoop_rho_of_copy(&running)? {
        return Ok(scoop_rho);
    }
    // The service started this process by the path it keeps, which may lead
    // to the next version already while this one still runs.
    if own_service::in_service() && running.exists() {
        return Ok(kept_path(running));
    }
    let found = installed_rho()?;
    // A shim, as mise and Scoop put on the PATH, is not rho itself.
    let program = match std::env::current_exe() {
        Ok(exe) if exe.exists() && !same_file(&exe, &found) => exe,
        _ => found,
    };
    Ok(kept_path(program))
}

/// The `rho` a service runs: as this process was started, so a service
/// keeps following a symlink an update moves, rather than the file it
/// pointed to.
pub(crate) fn installed_rho() -> anyhow::Result<PathBuf> {
    let started = std::env::args_os().next().map(PathBuf::from);
    // A bare name ran from the PATH, so find it there as the shell did.
    if let Some(found) = started
        .filter(|name| name.components().count() == 1)
        .and_then(|name| which::which(name).ok())
    {
        return Ok(found);
    }
    let running = daemon::started_path().context("could not find the rho executable")?;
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

/// `path` by the name that also leads to the next version.
pub(crate) fn kept_path(path: PathBuf) -> PathBuf {
    installation::mise_latest(&path).unwrap_or(path)
}

fn same_file(a: &Path, b: &Path) -> bool {
    same_file::is_same_file(a, b).unwrap_or(false)
}

/// Turns the service on for this rho, with this process's environment, and
/// has it run on after a logout where it can. `daemon` is where the running
/// one is. Blocking.
pub(crate) fn turn_on(paths: &DaemonPaths, daemon: Daemon) -> anyhow::Result<AfterLogout> {
    let service = turn_on_as_is(paths, daemon)?;
    // A person wants it now, so rho may move their older services into it.
    let noted = service.note_replaced(|replaced| replaced.declined = false);
    let after_logout = service.keep_running_after_logout();
    noted.context("the service is on, but rho could not forget that you turned it off before")?;
    Ok(after_logout)
}

/// [`turn_on`], leaving whether it runs on after a logout as it is
/// ([`OwnService::runs_on_after_logout`]). Blocking.
pub(crate) fn turn_on_as_is(paths: &DaemonPaths, daemon: Daemon) -> anyhow::Result<OwnService> {
    let turned_on = || {
        let service = OwnService::of(paths)?;
        let program = program()?;
        // Starts rho, so it ends a stop, as any command that does, and
        // before the service's process could find it.
        let was_stopped = own_service::is_stopped(paths);
        own_service::clear_stop(paths)?;
        service
            .turn_on(&program, std::env::vars_os(), daemon)
            .inspect_err(|_| {
                if was_stopped {
                    own_service::mark_stopped(paths);
                }
            })?;
        Ok(service)
    };
    turned_on()
        .map_err(|error: anyhow::Error| anyhow::anyhow!("could not turn the service on: {error:#}"))
}

/// [`turn_on_as_is`] unless it is on, or a person turned it off or has one of
/// their own ([`own_service::Standing`]): what rho does by itself. Blocking.
pub(crate) fn turn_on_if_open(paths: &DaemonPaths, daemon: Daemon) -> anyhow::Result<()> {
    let service = OwnService::of(paths)?;
    let is_open = service.standing()? == own_service::Standing::Open;
    if is_open && service.state()? == ServiceState::Off {
        turn_on_as_is(paths, daemon)?;
        tracing::info!("turned the rho service on, to take the place of older ones");
    }
    Ok(())
}

/// What keeps the daemon running once it accepts connections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeptRunning {
    /// The service did already.
    Already,
    /// The service, turned on just now.
    TurnedOn {
        after_logout: AfterLogout,
        /// A person had turned it off before.
        had_declined: bool,
    },
    /// Nothing: a person disabled the service.
    Disabled,
    /// Nothing: this machine or this rho home has no service, or it could
    /// not be turned on, as the log says.
    Impossible,
}

impl KeptRunning {
    /// What has the service be as it was before; `None` where nothing
    /// changed.
    pub(crate) fn undo(self) -> Option<fn(&DaemonPaths, Daemon) -> anyhow::Result<()>> {
        match self {
            Self::TurnedOn {
                had_declined: true, ..
            } => Some(turn_off_again),
            Self::TurnedOn {
                had_declined: false,
                ..
            } => Some(turn_off),
            Self::Already | Self::Disabled | Self::Impossible => None,
        }
    }
}

/// Turns the service on, unless a person disabled it. Blocking.
pub(crate) fn keep_running(paths: &DaemonPaths, daemon: Daemon) -> KeptRunning {
    let kept = || {
        let service = OwnService::of(paths)?;
        if let ServiceState::On { .. } = service.state()? {
            return Ok(KeptRunning::Already);
        }
        if service.written()?.is_some_and(|written| !written.off) {
            return Ok(KeptRunning::Disabled);
        }
        let had_declined = replaced_services::read(paths)?.declined;
        let after_logout = turn_on(paths, daemon)?;
        Ok(KeptRunning::TurnedOn {
            after_logout,
            had_declined,
        })
    };
    kept().unwrap_or_else(|error: anyhow::Error| {
        tracing::warn!("nothing keeps rho running: {error:#}");
        KeptRunning::Impossible
    })
}

/// What a person should know once the service is on, of when they log out.
pub(crate) fn after_logout_text(after_logout: AfterLogout) -> Option<&'static str> {
    match after_logout {
        AfterLogout::KeepsRunning => Some("rho keeps running after you log out"),
        AfterLogout::Stops => {
            Some("rho stops when you log out; to change that: `sudo loginctl enable-linger $USER`")
        }
        _ => None,
    }
}

/// The unit of a person's own that runs the daemon now. Blocking.
pub(crate) fn other_unit(paths: &DaemonPaths) -> Option<String> {
    OwnService::of(paths).ok()?.other_unit()
}

/// Turns the service off as a person asked, leaving `daemon` running: rho
/// moves no older service into it from then on. One whose move is unfinished
/// runs on its own again, and one that moved stays gone. Its caller had the
/// listen record name no address. Blocking.
pub(crate) fn decline(paths: &DaemonPaths, daemon: Daemon) -> anyhow::Result<()> {
    let note = |service: OwnService| {
        let _held = replaced_services::hold(paths)?;
        for there in replaced_services::read(paths)?.unfinished() {
            let files = service.old_service(&there.service);
            replaced_services::restore(paths, &files)?;
            files.start()?;
        }
        service.note_replaced(|replaced| {
            replaced.declined = true;
            replaced.moves.clear();
        })
    };
    let noted = OwnService::of(paths).map_or(Ok(()), note);
    // Also where that failed: it is what the person asked for.
    turn_off(paths, daemon)?;
    noted.context("the service is off, but rho could not note that you turned it off")
}

/// Turns the service off, which a person had done before it was turned on
/// for them. Its caller holds [`replaced_services::hold`]'s lock since then,
/// so no older service moved meanwhile. Blocking.
fn turn_off_again(paths: &DaemonPaths, daemon: Daemon) -> anyhow::Result<()> {
    let noted = OwnService::of(paths)?.note_replaced(|replaced| replaced.declined = true);
    turn_off(paths, daemon)?;
    noted
}

/// Turns the service off, leaving `daemon` running. Blocking.
pub(crate) fn turn_off(paths: &DaemonPaths, daemon: Daemon) -> anyhow::Result<()> {
    let turned_off = || match OwnService::of(paths) {
        Ok(service) => service.turn_off(daemon),
        // Where there can be none, none is on.
        Err(NoService::NoManager(_) | NoService::OtherHome) => Ok(()),
        #[cfg(debug_assertions)]
        Err(NoService::DebugBuild) => Ok(()),
        Err(error @ NoService::NoAccount(_)) => Err(error.into()),
    };
    turned_off().map_err(|error| anyhow::anyhow!("could not turn the service off: {error:#}"))
}

/// Whether `program` is the rho the service would run. Blocking.
pub(crate) fn is_this_rho(program: &Path) -> bool {
    self::program().is_ok_and(|this| same_file(program, &this))
}

/// The service as `rho/daemon/status` says it. Blocking.
pub(crate) fn status(paths: &DaemonPaths) -> ServiceStatus {
    let state = || anyhow::Ok(OwnService::of(paths)?.state()?);
    match state() {
        Ok(ServiceState::On { .. }) => ServiceStatus::On,
        Ok(ServiceState::Off) => ServiceStatus::Off,
        Err(error) => ServiceStatus::unavailable(format!("{error:#}")),
    }
}

/// The service, when it is on and runs this rho. Blocking.
pub(crate) fn running_this_rho(paths: &DaemonPaths) -> Option<OwnService> {
    let service = OwnService::of(paths).ok()?;
    match service.state().ok()? {
        ServiceState::On { program: runs } => same_file(&runs, &program().ok()?).then_some(service),
        ServiceState::Off => None,
    }
}

/// What an update that put the new rho at a path of its own means for the
/// daemon the service runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AfterUpdate {
    /// It runs the updated rho's path, and restarts onto it by itself.
    Follows,
    /// Nothing newer was installed.
    Unchanged,
    /// The service is off, or does not run the updated rho.
    NotItsRho,
}

/// What the update that `updated`, the rho before it, ran means for the
/// service's daemon. Blocking.
pub(crate) fn after_update(paths: &DaemonPaths, updated: &Executable) -> AfterUpdate {
    let state = OwnService::of(paths)
        .ok()
        .and_then(|service| service.state().ok());
    let path = updated.path();
    match state {
        Some(ServiceState::On { program: runs }) if installation::same_mise_tool(&runs, path) => {
            // One that ran by way of `latest` finds the new rho there.
            if updated.replacement().is_some() || !same_file(&runs, path) {
                AfterUpdate::Follows
            } else if installation::mise_latest(path).is_some() {
                AfterUpdate::Unchanged
            } else {
                // It runs that one version, which nothing leads on from.
                AfterUpdate::NotItsRho
            }
        }
        Some(ServiceState::On { .. } | ServiceState::Off) | None => AfterUpdate::NotItsRho,
    }
}

/// Has the service that ran this rho run `program` from its next start.
/// Blocking.
pub(crate) fn follow(paths: &DaemonPaths, program: &Path) -> anyhow::Result<()> {
    match running_this_rho(paths) {
        // An update may have replaced what its path leads to already.
        Some(service) if !same_file(program, &self::program()?) => {
            service.turn_on(program, std::env::vars_os(), Daemon::of_this_process())
        }
        Some(_) | None => Ok(()),
    }
}

/// Which daemon a start may leave running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Which {
    /// This rho's, or a newer one the service runs.
    ThisOrNewer,
    /// This build's own.
    ThisBuild,
}

/// Starts the daemon through the service, where it is on and runs the rho
/// that `which` allows. `false` where the caller starts the daemon itself.
pub(crate) async fn start(paths: &DaemonPaths, which: Which) -> bool {
    match try_start(paths, which).await {
        Ok(started) => started,
        Err(error) => {
            let error = format!("{error:#}");
            tracing::warn!(%error, "could not start the rho daemon through its service");
            false
        }
    }
}

async fn try_start(paths: &DaemonPaths, which: Which) -> anyhow::Result<bool> {
    let found = {
        let paths = paths.clone();
        blocking(move || {
            let Ok(service) = OwnService::of(&paths) else {
                return Ok(None);
            };
            Ok(match service.state()? {
                ServiceState::On { program: runs } => Some((service, runs, program()?)),
                ServiceState::Off => None,
            })
        })
        .await?
    };
    let Some((service, runs, this)) = found else {
        return Ok(false);
    };
    if !same_file(&runs, &this) {
        let older = match daemon::probe_version(&runs).await {
            Ok(theirs) => crate::update::version_is_newer(env!("CARGO_PKG_VERSION"), &theirs),
            // It may be a newer one all the same.
            Err(error) if error.is_transient() && runs.exists() => {
                return Err(error).with_context(|| format!("could not probe {}", runs.display()))
            }
            Err(_) => true,
        };
        if older && installation::same_mise_tool(&runs, &this) {
            let service = service.clone();
            tracing::info!(program = %this.display(), "the rho service now runs this rho");
            blocking(move || service.turn_on(&this, std::env::vars_os(), Daemon::Elsewhere))
                .await?;
        } else if older || which == Which::ThisBuild {
            return Ok(false);
        }
    }
    let paths = paths.clone();
    blocking(move || {
        let started = Instant::now();
        let mut asked: Option<Instant> = None;
        while daemon::lock_holder(&paths) == LockHolder::Nobody {
            if started.elapsed() >= SERVICE_START_TIMEOUT {
                anyhow::bail!(
                    "it did not start within SERVICE_START_TIMEOUT ({SERVICE_START_TIMEOUT:?})"
                );
            }
            if asked.is_none_or(|asked| asked.elapsed() >= ASK_AGAIN_AFTER) {
                service.start()?;
                asked = Some(Instant::now());
            } else {
                std::thread::sleep(LOCK_POLL_INTERVAL);
            }
        }
        Ok(true)
    })
    .await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)?
}
