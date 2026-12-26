//! Asking Task Scheduler to start or stop the bridge's scheduled task, the
//! service `rho daemon bridge setup` registers on Windows, through
//! `schtasks`. The task is this user's own: registering, running and
//! deleting it needs no elevation. systemd's and launchd's files, found
//! here only when brought from another machine, run under nothing.

use std::{
    io,
    os::windows::process::CommandExt as _,
    path::Path,
    process::{Command, Output, Stdio},
};

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::daemon::service::{
    Registration, RunningService, ServiceFiles, ServiceManager, TASK_FOLDER,
};

/// What a debug build takes as the prefix of a task's path in place of
/// [`TASK_FOLDER`], so each test registers its tasks under a name of its
/// own (`\rho-test\<uuid>-`), never the user's.
#[cfg(debug_assertions)]
const TASK_FOLDER_VARIABLE: &str = "RHO_TEST_TASK_FOLDER";

/// The task `unit` by its full path, in [`TASK_FOLDER`].
pub(super) fn task_path(unit: &str) -> String {
    #[cfg(debug_assertions)]
    if let Ok(folder) = std::env::var(TASK_FOLDER_VARIABLE) {
        return format!("{folder}{unit}");
    }
    format!("{TASK_FOLDER}{unit}")
}

/// Ends the task `unit` and deletes it, so Task Scheduler neither runs it
/// nor starts it again; a task already gone is no error. Ending it ends
/// only the process the task started, not a bridge that took over from
/// it, which the caller ends itself.
pub(in crate::daemon) fn stop_service(manager: ServiceManager, unit: &str) -> io::Result<()> {
    not_here(manager)?;
    let task = task_path(unit);
    if !registered(&task)? {
        return Ok(());
    }
    // Fails for a task that does not run, which is what it asks for.
    let _ = schtasks(&["/end", "/tn", &task]);
    schtasks(&["/delete", "/tn", &task, "/f"]).map(drop)
}

/// Ends the task `unit` and leaves it registered.
pub(in crate::daemon) fn pause_service(manager: ServiceManager, unit: &str) -> io::Result<()> {
    not_here(manager)?;
    // Fails for a task that does not run, which is what it asks for.
    let _ = schtasks(&["/end", "/tn", &task_path(unit)]);
    Ok(())
}

/// Registers the task `unit` from `definition`, which also starts it.
pub(in crate::daemon) fn enable_service(
    manager: ServiceManager,
    unit: &str,
    definition: &Path,
) -> io::Result<()> {
    not_here(manager)?;
    register(&task_path(unit), definition)
}

fn register(task: &str, definition: &Path) -> io::Result<()> {
    let definition = definition.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a task definition's path is not UTF-8",
        )
    })?;
    schtasks(&["/create", "/tn", task, "/xml", definition, "/f"]).map(drop)
}

/// Registers the task `unit` from `definition`, always for
/// [`Registration::Replace`] and only when none is registered for
/// [`Registration::IfAbsent`], and runs it, which its `IgnoreNew` makes a
/// no-op while it runs.
pub(in crate::daemon) fn start_service(
    manager: ServiceManager,
    unit: &str,
    definition: &Path,
    registration: Registration,
) -> io::Result<()> {
    not_here(manager)?;
    let task = task_path(unit);
    let registers = match registration {
        Registration::Replace => {
            // Re-registering may leave a running instance running, which
            // `IgnoreNew` would let keep the new definition from starting.
            let _ = schtasks(&["/end", "/tn", &task]);
            true
        }
        Registration::IfAbsent => !registered(&task)?,
    };
    if registers {
        register(&task, definition)?;
    }
    schtasks(&["/run", "/tn", &task]).map(drop)
}

/// Task Scheduler reads a definition as [`start_service`] registers it.
pub(in crate::daemon) fn reload_services(manager: ServiceManager) -> io::Result<()> {
    not_here(manager)
}

/// systemd's linger, which nothing on Windows has.
pub(crate) fn keep_user_services_running() -> io::Result<bool> {
    Err(no_systemd())
}

/// [`keep_user_services_running`]'s, only read.
pub(crate) fn user_services_keep_running() -> io::Result<bool> {
    Err(no_systemd())
}

fn no_systemd() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "systemd does not run on Windows",
    )
}

/// How Task Scheduler runs `service`; `None` for a task it does not have or
/// that is disabled. Its process is not known, as a bridge an update started
/// is no longer the task's.
pub(in crate::daemon) fn running_service(
    service: &ServiceFiles,
) -> io::Result<Option<RunningService>> {
    if service.manager != ServiceManager::TaskScheduler {
        return Ok(None);
    }
    let registered = super::own_service::own_service_enabled(service)?;
    Ok(registered.then_some(RunningService {
        pid: None,
        foreign_setting: None,
        // Task Scheduler runs its own copy.
        linked: false,
        starts_itself: true,
    }))
}

/// Fails for the managers that do not run on Windows: a file found under
/// their names was brought from another machine and nothing runs it.
fn not_here(manager: ServiceManager) -> io::Result<()> {
    let name = match manager {
        ServiceManager::TaskScheduler => return Ok(()),
        ServiceManager::Systemd => "systemd",
        ServiceManager::Launchd => "launchd",
    };
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{name} does not run on Windows"),
    ))
}

/// Whether Task Scheduler has the task at `task`, its full path.
fn registered(task: &str) -> io::Result<bool> {
    // `/query` fails alike for a missing task and a refused one; either
    // way there is nothing here to stop, and registering says why not.
    Ok(run(&["/query", "/tn", task])?.status.success())
}

/// Runs `schtasks` with `args`. The error names the command and carries
/// what it printed.
fn schtasks(args: &[&str]) -> io::Result<Output> {
    let output = run(args)?;
    if output.status.success() {
        return Ok(output);
    }
    Err(io::Error::other(format!(
        "`schtasks {}` failed with {}: {}",
        args.join(" "),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

fn run(args: &[&str]) -> io::Result<Output> {
    Command::new("schtasks")
        .args(args)
        .stdin(Stdio::null())
        // A daemon has no console window to lend it.
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("could not run `schtasks {}`: {error}", args.join(" ")),
            )
        })
}
