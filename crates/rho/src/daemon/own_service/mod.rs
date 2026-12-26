//! The one service that keeps rho running: `rho.service` under systemd, the
//! agent `dev.rho` under launchd, and the scheduled task `\rho\rho` on
//! Windows, each running `rho daemon run`.
//!
//! Nothing here asks a service manager about it without a [`ServiceName`],
//! which only [`ServiceName::of`] gives out.
//!
//! The manager's process and a daemon a client started never fight over the
//! rho home: the process waits for the daemon's lock ([`wait_for_turn`]),
//! so whichever daemon runs is followed by the service's.

mod failed_start;
mod name;
mod process;
mod stop_marker;
mod text;

use std::{
    ffi::OsString,
    fs::File,
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::Context as _;
use rho_protocol::AfterLogout;

pub(crate) use failed_start::{wait_after_failed_start, FailedStart};
#[cfg(debug_assertions)]
pub(in crate::daemon) use name::TEST_NAME_VARIABLE;
pub(crate) use name::{NoService, ServiceName};
pub(crate) use process::in_service;
pub(in crate::daemon) use process::pass_on;
pub use process::take_service_variable;
pub(crate) use stop_marker::clear as clear_stop;
pub(crate) use stop_marker::{
    is_stopped, mark_ending, mark_stopped, mark_stopped_by_rho,
    stopped_by_person_since_this_process,
};

use super::{
    executable_copy,
    lock::{self, DaemonLock, LockError},
    platform,
    replaced_services::{self, ReplacedServices},
    service::{find_services, ServiceFiles, ServiceManager},
    DaemonPaths, RunFrom,
};
use text::Saved;

/// Rho's own service on this machine, installed or not.
#[derive(Clone, Debug)]
pub(crate) struct OwnService {
    name: ServiceName,
    manager: ServiceManager,
    /// The account's home, where its manager looks for definitions.
    account_home: PathBuf,
    paths: DaemonPaths,
}

/// Whether the service keeps rho running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ServiceState {
    /// It starts this rho at login and after a crash.
    On { program: PathBuf },
    /// It is not installed, or a person disabled it.
    Off,
}

/// Where the running daemon is as its service is turned off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Daemon {
    /// Maybe the service's own process, which nothing may stop.
    MayBeInService,
    /// None runs, or one a client started.
    Elsewhere,
}

impl Daemon {
    /// Where the daemon is that runs in this process.
    pub(crate) fn of_this_process() -> Self {
        if in_service() {
            Self::MayBeInService
        } else {
            Self::Elsewhere
        }
    }
}

/// What a person had the service be, for a rho that would turn it on by
/// itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    /// It is on, or nobody ever decided about it.
    Open,
    /// They turned it off, or disabled it.
    Off,
    /// They wrote a file of its name.
    ByHand { unit: String },
}

/// The definition rho wrote, whether or not a person disabled the service.
#[derive(Clone, Debug)]
pub(crate) struct Written {
    pub(crate) files: ServiceFiles,
    /// Turned off, and there only until the daemon that runs in it ends.
    pub(crate) off: bool,
}

impl OwnService {
    /// The service of the rho home of `paths`, where it may have one and
    /// this system has a manager for it.
    pub(crate) fn of(paths: &DaemonPaths) -> Result<Self, NoService> {
        let name = ServiceName::of(paths)?;
        Ok(Self {
            manager: platform::service_manager().map_err(NoService::NoManager)?,
            account_home: platform::account_home().map_err(NoService::NoAccount)?,
            name,
            paths: paths.clone(),
        })
    }

    /// The unit of a person's own that runs the daemon now, where that can
    /// be told: this service takes its place.
    pub(crate) fn other_unit(&self) -> Option<String> {
        let daemon = lock::holder(&self.paths).record()?;
        platform::unit_that_started(daemon.pid).filter(|unit| *unit != self.name.unit)
    }

    /// Its files as they are now.
    pub(crate) fn files(&self) -> ServiceFiles {
        let unit = match self.manager {
            ServiceManager::Systemd => &self.name.unit,
            ServiceManager::Launchd => &self.name.label,
            ServiceManager::TaskScheduler => &self.name.task,
        };
        self.locate(unit)
    }

    fn locate(&self, unit: &str) -> ServiceFiles {
        let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        ServiceFiles::locate(
            self.manager,
            unit,
            &self.account_home,
            xdg_config_home.as_deref(),
        )
    }

    /// What rho saved for it. A file a person wrote under its name is not.
    pub(crate) fn written(&self) -> anyhow::Result<Option<Written>> {
        let files = self.files();
        Ok(match Saved::of(&files)? {
            Saved::Ours { record, .. } => Some(Written {
                files,
                off: record.off,
            }),
            Saved::ByHand | Saved::Absent => None,
        })
    }

    /// Whether it is on. Asks the manager where the files don't tell.
    pub(crate) fn state(&self) -> anyhow::Result<ServiceState> {
        let files = self.files();
        Ok(match Saved::of(&files)? {
            Saved::Ours { record, .. } if !record.off && platform::own_service_enabled(&files)? => {
                ServiceState::On {
                    program: record.program,
                }
            }
            Saved::Ours { .. } | Saved::ByHand | Saved::Absent => ServiceState::Off,
        })
    }

    /// What a person had it be. Asks the manager where the files don't tell.
    pub(crate) fn standing(&self) -> anyhow::Result<Standing> {
        if replaced_services::read(&self.paths)?.declined {
            return Ok(Standing::Off);
        }
        let files = self.files();
        Ok(match Saved::of(&files)? {
            Saved::Absent => Standing::Open,
            Saved::Ours { record, .. } if !record.off && platform::own_service_enabled(&files)? => {
                Standing::Open
            }
            Saved::Ours { .. } => Standing::Off,
            Saved::ByHand => Standing::ByHand { unit: files.unit },
        })
    }

    /// The services saved for this account's bridge and MCP server of their
    /// own, which its manager here runs or could.
    pub(crate) fn old_services(&self) -> Vec<ServiceFiles> {
        let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let mut services = find_services(&self.account_home, xdg_config_home);
        services.retain(|service| service.manager == self.manager);
        services
    }

    /// The files of the old service `unit`, saved or not.
    pub(crate) fn old_service(&self, unit: &str) -> ServiceFiles {
        self.locate(unit)
    }

    /// Has `edit` change what rho knows of the services this one takes the
    /// place of ([`replaced_services`]). Blocking.
    pub(crate) fn note_replaced(
        &self,
        edit: impl FnOnce(&mut ReplacedServices),
    ) -> anyhow::Result<()> {
        let _changing = self.lock()?;
        let before = replaced_services::read(&self.paths)?;
        let mut replaced = before.clone();
        edit(&mut replaced);
        if replaced == before {
            return Ok(());
        }
        replaced_services::write(&self.paths, &replaced)
    }

    /// Installs it to run `program` with what an auto-started daemon keeps
    /// of `inherited`, or refreshes it, and starts it. `daemon` keeps
    /// running: the service's process waits for it to end. A failure leaves
    /// it as it was.
    ///
    /// launchd goes on with the settings it loaded while the daemon runs in
    /// the agent, and takes the new ones at the next login or start.
    pub(crate) fn turn_on(
        &self,
        program: &Path,
        inherited: impl IntoIterator<Item = (OsString, OsString)>,
        daemon: Daemon,
    ) -> anyhow::Result<()> {
        let _changing = self.lock()?;
        let files = self.files();
        let before = Saved::of(&files)?;
        let was_enabled = match &before {
            Saved::Ours { record, .. } => !record.off && platform::own_service_enabled(&files)?,
            Saved::ByHand | Saved::Absent => false,
        };
        if before == Saved::ByHand {
            anyhow::bail!(
                "{} was not written by rho; move it away first",
                files.definition.display()
            );
        }
        let text = text::render(&files, program, &self.paths.home, inherited)?;
        files
            .save_private(&text)
            .with_context(|| format!("could not write {}", files.definition.display()))?;
        let started = || {
            platform::register_own_service(&files, &self.paths, daemon)?;
            platform::start_own_service(&files)
        };
        started().map_err(|error| {
            if let Err(error) = self.put_back(&before, was_enabled, daemon) {
                let error = format!("{error:#}");
                tracing::warn!(%error, "could not put the rho service back as it was");
            }
            error.into()
        })
    }

    /// Has the service be `before` again, which [`Self::turn_on`] changed.
    fn put_back(&self, before: &Saved, was_enabled: bool, daemon: Daemon) -> anyhow::Result<()> {
        // Found again, with the links the manager made meanwhile.
        let files = self.files();
        match before {
            Saved::Ours { text, .. } => {
                files.save_private(text)?;
                if was_enabled {
                    platform::register_own_service(&files, &self.paths, daemon)?;
                    platform::start_own_service(&files)?;
                } else {
                    platform::unregister_own_service(&files, &self.paths, daemon)?;
                    platform::disable_own_service(&files)?;
                }
            }
            Saved::Absent | Saved::ByHand => {
                let unregistered = platform::unregister_own_service(&files, &self.paths, daemon);
                files.delete()?;
                unregistered?;
                files.forget()?;
            }
        }
        Ok(())
    }

    /// Removes it. `daemon` goes on, and so does what its sessions started.
    pub(crate) fn turn_off(&self, daemon: Daemon) -> anyhow::Result<()> {
        let _changing = self.lock()?;
        let files = self.files();
        let Saved::Ours { record, text } = Saved::of(&files)? else {
            return Ok(());
        };
        platform::unregister_own_service(&files, &self.paths, daemon)?;
        match (self.manager, daemon) {
            // systemd forgets `KillMode=process` if it reloads without the
            // file, and would then end a session's work with the daemon.
            (ServiceManager::Systemd, Daemon::MayBeInService) => {
                files.save_private(&text::turned_off(&text, &record)?)?;
            }
            _ => {
                files.delete()?;
                files.forget()?;
            }
        }
        Ok(())
    }

    /// Has the daemon keep running once the user logs out, where that is a
    /// setting of its own: systemd's linger, which stays when the service is
    /// turned off, as something else may rely on it.
    pub(crate) fn keep_running_after_logout(&self) -> AfterLogout {
        match self.manager {
            ServiceManager::Systemd => match platform::keep_user_services_running() {
                Ok(true) => AfterLogout::Unchanged,
                Ok(false) => AfterLogout::KeepsRunning,
                Err(error) => {
                    tracing::warn!(%error, "could not turn on systemd linger");
                    AfterLogout::Stops
                }
            },
            ServiceManager::Launchd | ServiceManager::TaskScheduler => AfterLogout::Unchanged,
        }
    }

    /// Whether the daemon in it runs on once the user logs out. Changes
    /// nothing. Always so where that is no setting of its own, as
    /// [`Self::keep_running_after_logout`] says.
    pub(crate) fn runs_on_after_logout(&self) -> io::Result<bool> {
        match self.manager {
            ServiceManager::Systemd => platform::user_services_keep_running(),
            ServiceManager::Launchd | ServiceManager::TaskScheduler => Ok(true),
        }
    }

    /// Starts it, unless its process runs already. Blocks for at most the
    /// manager's time limit.
    pub(crate) fn start(&self) -> io::Result<()> {
        platform::start_own_service(&self.files())
    }

    /// Stops its manager from starting it again until something asks for it,
    /// as when it fails at every start.
    pub(crate) fn stop(&self) -> io::Result<()> {
        platform::stop_own_service(&self.files())
    }

    /// Removes what [`Self::turn_off`] left for the daemon that ran in the
    /// service. That daemon calls it as the last thing it does: systemd
    /// keeps the settings it read until told to reload. It waits for no
    /// command that changes the service, which could hang and the daemon's
    /// end with it; what that leaves, the next daemon's start removes.
    pub(crate) fn remove_leftovers(&self) -> anyhow::Result<()> {
        let (lock, path) = self.lock_file()?;
        match fs2::FileExt::try_lock_exclusive(&lock) {
            Ok(()) => {}
            Err(error) if lock::is_contended(&error) => {
                tracing::info!("the rho service is being changed; not looking for its leftovers");
                return Ok(());
            }
            Err(error) => {
                return Err(error).with_context(|| format!("could not lock {}", path.display()))
            }
        }
        let files = self.files();
        if let Saved::Ours { record, .. } = Saved::of(&files)? {
            if record.off {
                files.delete()?;
                if !in_service() {
                    files.forget()?;
                }
            }
        }
        Ok(())
    }

    /// Held while the service changes, so of two commands the last one wins
    /// whole.
    fn lock(&self) -> anyhow::Result<File> {
        let (lock, path) = self.lock_file()?;
        fs2::FileExt::lock_exclusive(&lock)
            .with_context(|| format!("could not lock {}", path.display()))?;
        Ok(lock)
    }

    /// The file whose lock says the service is being changed, and its path.
    fn lock_file(&self) -> anyhow::Result<(File, PathBuf)> {
        self.paths.prepare_state_dir()?;
        let path = self.paths.service_lock();
        let file = platform::open_lock_file(&path)
            .with_context(|| format!("could not open {}", path.display()))?;
        Ok((file, path))
    }
}

/// Has a copy of `executable` run the daemon in this process's place where
/// the installed file must stay free, as Scoop's must ([`RunFrom::Copy`]).
/// `Ok(true)` once the copy runs and this process should exit.
pub(crate) fn move_to_copy(executable: &Path, paths: &DaemonPaths) -> io::Result<bool> {
    if RunFrom::of(executable) == RunFrom::Installed {
        return Ok(false);
    }
    let copy = executable_copy::stage(executable, &paths.copies_dir())?;
    platform::run_copy(&copy, paths)?;
    Ok(true)
}

/// What the service's process does once it is its turn.
#[derive(Debug)]
pub(crate) enum Turn {
    Run(DaemonLock),
    /// A person stopped the daemon, or turned the service off.
    StayStopped,
}

/// Waits, as the service's process, until no other daemon of the rho home
/// runs. Blocks for as long as one does.
pub(crate) fn wait_for_turn(paths: &DaemonPaths) -> Result<Turn, LockError> {
    // Only where the manager starts a stopped daemon by itself.
    let login = platform::login_restarting_services();
    wait_for_turn_observing(paths, process::started(), login, || {})
}

/// [`wait_for_turn`] of a process that started at `started`, in a login from
/// `login` on that starts it again however it ends. Calls `on_held` once it
/// found another daemon, so a test ends that one only then.
fn wait_for_turn_observing(
    paths: &DaemonPaths,
    started: SystemTime,
    login: Option<SystemTime>,
    on_held: impl FnOnce(),
) -> Result<Turn, LockError> {
    if login.is_some_and(|login| stop_marker::stopped_since(paths, login)) {
        return Ok(Turn::StayStopped);
    }
    // `off` leaves the daemon in the service, whose manager starts it again
    // should it crash. Reads files only, as it may hold the lock.
    let turned_off = || {
        OwnService::of(paths).is_ok_and(|service| match Saved::of(&service.files()) {
            // `off` keeps systemd's file while the daemon runs in the
            // service. Without one, this process looks elsewhere than
            // its manager, by another `XDG_CONFIG_HOME`.
            Ok(Saved::Absent) => service.manager != ServiceManager::Systemd,
            Ok(Saved::Ours { record, .. }) => record.off,
            Ok(Saved::ByHand) | Err(_) => false,
        })
    };
    let (lock, before) = match lock::acquire(paths) {
        // A daemon may have been stopped since this process started, before
        // it came to wait.
        Ok(_) if stop_marker::stopped_since(paths, started) => return Ok(Turn::StayStopped),
        Ok(_) if turned_off() => return Ok(Turn::StayStopped),
        Ok(lock) => return Ok(Turn::Run(lock)),
        Err(LockError::AlreadyRunning { record }) => {
            let next = lock::open_lock_file(&paths.successor_lock())?;
            // One is enough, as Task Scheduler may start a second.
            match lock::past_forks(|| fs2::FileExt::try_lock_exclusive(&next)) {
                Ok(()) => {}
                Err(error) if lock::is_contended(&error) => return Ok(Turn::StayStopped),
                Err(source) => {
                    return Err(LockError::Io {
                        path: paths.successor_lock(),
                        source,
                    })
                }
            }
            platform::record_waiting(paths);
            // Turned off as this process came to wait.
            if turned_off() {
                return Ok(Turn::StayStopped);
            }
            on_held();
            (lock::acquire_waiting(paths)?, record)
        }
        Err(error) => return Err(error),
    };
    // The daemon before this one ended while this one waited.
    if stop_marker::is_stopped(paths) || turned_off() {
        return Ok(Turn::StayStopped);
    }
    if let Some(before) = before {
        // The record may be a crashed daemon's, whose pid is another
        // process's by now.
        if let Err(error) = platform::wait_for_predecessor(before.pid) {
            tracing::warn!(%error, "could not wait for the daemon before this one to exit");
        }
    }
    Ok(Turn::Run(lock))
}

/// Whether the service's process waits for the running daemon to end.
pub(crate) fn successor_waits(paths: &DaemonPaths) -> bool {
    let Ok(next) = lock::open_lock_file(&paths.successor_lock()) else {
        return false;
    };
    match fs2::FileExt::try_lock_shared(&next) {
        Ok(()) => {
            let _ = fs2::FileExt::unlock(&next);
            false
        }
        Err(error) => lock::is_contended(&error),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
