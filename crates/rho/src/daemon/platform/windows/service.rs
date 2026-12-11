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
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
        CREATE_NO_WINDOW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    },
};

use crate::daemon::service::ServiceManager;

/// The Task Scheduler folder of rho's tasks.
const TASK_FOLDER: &str = "\\rho\\";

/// What a debug build takes as [`TASK_FOLDER`], so each test registers its
/// tasks in a folder of its own (`\rho-test-<uuid>\`), never the user's.
#[cfg(debug_assertions)]
const TASK_FOLDER_VARIABLE: &str = "RHO_TEST_TASK_FOLDER";

/// How long ending a bridge waits for it to be gone.
//
// Tripwire: `TerminateProcess` only starts the teardown, which frees the
// bridge's port once the process is gone; that takes as long as closing its
// handles, well under a second for a process that runs no turns.
const END_TIMEOUT: Duration = Duration::from_secs(5);

/// The task `unit` by its full path, in [`TASK_FOLDER`].
fn task_path(unit: &str) -> String {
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

/// Registers the task `unit` from `definition` unless it is registered,
/// and runs it, which its `IgnoreNew` makes a no-op while it runs. A
/// definition written since must be unregistered by [`stop_service`]
/// first.
pub(in crate::daemon) fn start_service(
    manager: ServiceManager,
    unit: &str,
    definition: &Path,
) -> io::Result<()> {
    not_here(manager)?;
    let task = task_path(unit);
    if !registered(&task)? {
        let definition = definition.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "a task definition's path is not UTF-8",
            )
        })?;
        schtasks(&["/create", "/tn", &task, "/xml", definition, "/f"])?;
    }
    schtasks(&["/run", "/tn", &task]).map(drop)
}

/// Task Scheduler reads a definition as [`start_service`] registers it.
pub(in crate::daemon) fn reload_services(manager: ServiceManager) -> io::Result<()> {
    not_here(manager)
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

/// Ends process `pid`, a bridge its scheduled task left running, and waits
/// until it is gone, so its port is free. Ends nothing when no process has
/// that pid, or when the one that has it runs no `rho` executable, as a
/// stale record's pid the OS gave to another program would.
pub(crate) fn end_bridge(pid: u32) -> io::Result<()> {
    // SAFETY: the call takes no pointers.
    let process = unsafe {
        OpenProcess(
            PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            /*bInheritHandle*/ 0,
            pid,
        )
    };
    if process.is_null() {
        let error = io::Error::last_os_error();
        // No process has that pid: it exited already.
        return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(())
        } else {
            Err(error)
        };
    }
    let ended = terminate(process, pid);
    // SAFETY: `process` is the open handle `OpenProcess` returned, closed
    // once.
    unsafe { CloseHandle(process) };
    ended
}

/// [`end_bridge`] with `process` open on `pid`.
fn terminate(process: HANDLE, pid: u32) -> io::Result<()> {
    if !runs_rho(process)? {
        return Ok(());
    }
    // SAFETY: `process` is an open handle with the right to terminate it.
    if unsafe { TerminateProcess(process, 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let started = Instant::now();
    // SAFETY: as above, with the right to wait for it.
    match unsafe { WaitForSingleObject(process, END_TIMEOUT.as_millis() as u32) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "the bridge (pid {pid}) still ran END_TIMEOUT ({END_TIMEOUT:?}; waited {:?}) after it was ended",
                started.elapsed()
            ),
        )),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Whether `process` runs a `rho` executable: `rho.exe`, or a copy of one
/// (`rho-<size>-<time>.exe`).
fn runs_rho(process: HANDLE) -> io::Result<bool> {
    let mut path = vec![0_u16; 32_768];
    let mut len = path.len() as u32;
    // SAFETY: `path` is writable for `len` UTF-16 units, and the call
    // writes how many it used back to `len`.
    let named = unsafe {
        QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut len)
    };
    if named == 0 {
        return Err(io::Error::last_os_error());
    }
    let path = std::path::PathBuf::from(String::from_utf16_lossy(&path[..len as usize]));
    Ok(path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| {
            let stem = stem.to_ascii_lowercase();
            stem == "rho" || stem.starts_with("rho-")
        }))
}
