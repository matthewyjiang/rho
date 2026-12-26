//! Restarting (#1778): Windows cannot replace a running process with
//! another program, and a file lock does not pass to a child, so the daemon
//! stops as for any stop and starts its binary as a new process.
//!
//! The new process cannot create the daemon's pipes while the old one has
//! any instance of them open, and a closed instance stays open until the
//! process that closed it is gone. So the old process tells the new one its
//! pid as the handoff token, and the new one waits for it to exit before it
//! takes the lock and creates the pipes.
//!
//! Between the two nothing listens. A frontend that reconnects finds no
//! daemon and starts one, as it would after a stop; the two then race for
//! the lock, one runs, and the other exits. `rho daemon restart` waits for
//! whichever answers (`connect_restarting`).

use std::{
    ffi::OsString,
    io,
    net::TcpListener,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
};

use super::{files::open_lock_file, process::spawn_detached};
use crate::daemon::{own_service, paths::DaemonPaths, platform::TakenOver, server::Restarting};

/// How long a process that took over from another, a restarted daemon or
/// an upgraded HTTP server, waits for that one to exit.
//
// Tripwire. The one before has saved its work and released what it held by
// then, and exits as soon as starting this one returned, as both do, or
// after its `UNFINISHED_WORK_GRACE` (2 s) if a call hangs.
// Measured on the daemon with the debug binary over 300 restarts each:
// idle, it had always exited before this one looked; with all 16 cores
// loaded it was still running 2 times, for under 3 µs. Hitting the limit
// means it hung while exiting.
const PREDECESSOR_EXIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Stops this daemon, then starts `executable` with the arguments `args`
/// makes of this process's pid, the handoff token: the new process waits
/// for this one to exit, then takes the lock and creates the pipe itself.
/// `Ok` once it started, and this process should exit. An error comes once
/// the lock is released and the pipe closed, so the next client starts a
/// new daemon.
pub(in crate::daemon) fn relaunch(
    restarting: Restarting,
    executable: &Path,
    network: Vec<TcpListener>,
    args: impl FnOnce(Option<String>) -> Vec<OsString>,
) -> io::Result<()> {
    // Windows passes no socket on: the new process binds each address again.
    drop(network);
    let paths = restarting.paths.clone();
    // The service's process may wait for the lock this releases, and would
    // take it before the new process can, which alone continues the turns
    // this restart interrupts. The new one forgets the stop as it starts.
    let outside_service = !own_service::in_service();
    if outside_service {
        own_service::mark_stopped_by_rho(&paths);
    }
    restarting.release();
    tracing::info!(executable = %executable.display(), "starting the rho daemon again");
    let mut command = Command::new(executable);
    command
        .args(args(Some(std::process::id().to_string())))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    start_in_place(&mut command, &paths).inspect_err(|error| {
        if outside_service {
            let _ = own_service::clear_stop(&paths);
        }
        tracing::error!(
            executable = %executable.display(),
            %error,
            "could not start the rho daemon again; exiting"
        );
    })
}

/// Starts `command`, which takes this daemon's place. In the service it
/// shares this process's console, whose `conhost` the task runs for as long
/// as a process uses it: the task then goes on, and starts no second daemon.
fn start_in_place(command: &mut Command, paths: &DaemonPaths) -> io::Result<()> {
    if !own_service::in_service() {
        return spawn_detached(command, paths);
    }
    own_service::pass_on(command);
    command.current_dir(&paths.home).spawn().map(drop)
}

/// Starts `copy`, a copy of this rho, with this process's arguments, to run
/// the daemon in its place; this process then exits.
pub(in crate::daemon) fn run_copy(copy: &Path, paths: &DaemonPaths) -> io::Result<()> {
    let mut command = Command::new(copy);
    command
        .args(std::env::args_os().skip(1))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    start_in_place(&mut command, paths)
}

/// Waits for the daemon whose pid is `token` to exit, then opens the lock
/// file it released. The lock is the caller's to take, and only then the
/// pipe to create: a client that found no daemon meanwhile may have started
/// one, which then holds both.
pub(in crate::daemon) fn take_handoff(paths: &DaemonPaths, token: &str) -> io::Result<TakenOver> {
    let predecessor = token.parse::<u32>().map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("expected the pid of the daemon that restarted, got {token:?}: {error}"),
        )
    })?;
    wait_for_exit(predecessor)?;
    Ok(TakenOver {
        lock: open_lock_file(&paths.lock)?,
        socket: None,
        network: Vec::new(),
    })
}

/// Blocks until process `pid` has exited, which closes every handle it had,
/// at most [`PREDECESSOR_EXIT_TIMEOUT`].
pub(crate) fn wait_for_exit(pid: u32) -> io::Result<()> {
    // SAFETY: the call takes no pointers.
    let process = unsafe {
        OpenProcess(PROCESS_SYNCHRONIZE, /*bInheritHandle*/ 0, pid)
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
    let started = Instant::now();
    // SAFETY: `process` is the open handle `OpenProcess` returned, closed
    // once, after the wait.
    let waited = unsafe {
        let waited = WaitForSingleObject(process, PREDECESSOR_EXIT_TIMEOUT.as_millis() as u32);
        let error = io::Error::last_os_error();
        CloseHandle(process);
        (waited, error)
    };
    let elapsed = started.elapsed();
    match waited {
        (WAIT_OBJECT_0, _) => {
            tracing::debug!(pid, ?elapsed, "the process this one took over from has exited");
            Ok(())
        }
        (WAIT_TIMEOUT, _) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "process {pid}, which this one took over from, did not exit within PREDECESSOR_EXIT_TIMEOUT ({PREDECESSOR_EXIT_TIMEOUT:?}; waited {elapsed:?})"
            ),
        )),
        (_, error) => Err(error),
    }
}
