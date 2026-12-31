//! The daemon as a process: how it is detached from the client that starts
//! it, which of that client's variables describe the machine, and how it is
//! asked to stop without a protocol request.

use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::{
        ffi::OsStringExt as _,
        io::{AsRawHandle, FromRawHandle as _, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use rho_local_ipc::pipe::{self, Opened, PipeServer};
use tokio::signal::windows::{ctrl_break, ctrl_c, CtrlBreak, CtrlC};
use windows_sys::Win32::{
    Foundation::{
        SetHandleInformation, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, HANDLE,
        HANDLE_FLAG_INHERIT, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
        CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    },
};

use crate::daemon::{login_session::LoginSession, paths::DaemonPaths};

/// Where the daemon's files are, who it runs as, and its locale. `RHO_HOME`
/// is not here: the spawner pins it to the resolved home.
pub(in crate::daemon) const MACHINE_VARIABLES: &[&str] = &[
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    // What a Unix-style shell on Windows calls the profile.
    "HOME",
    "USERNAME",
    "USERDOMAIN",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    // Windows itself: sockets and the system libraries do not load without
    // them.
    "SystemRoot",
    "SystemDrive",
    "windir",
    "OS",
    "PROCESSOR_ARCHITECTURE",
    "NUMBER_OF_PROCESSORS",
    // The daemon's own executable lookups; a session's use its client's.
    "PATH",
    "PATHEXT",
    "COMSPEC",
    "PSModulePath",
    "TEMP",
    "TMP",
    // Where Scoop keeps its apps when not in its default folders, which the
    // daemon's update of a Scoop install runs Scoop from
    // (`update::unattended`).
    "SCOOP",
    "SCOOP_GLOBAL",
    // Model catalog caches.
    "XDG_CACHE_HOME",
    // The global ignore file of the `git` the write gate asks, and of
    // workspace walks.
    "XDG_CONFIG_HOME",
    "GIT_CONFIG_GLOBAL",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
];

/// Whether the environment variable `name` is the one `listed` names.
/// Windows ignores case in variable names: `Path` is `PATH`.
pub(in crate::daemon) fn is_variable(name: &str, listed: &str) -> bool {
    name.eq_ignore_ascii_case(listed)
}

/// Starts the daemon `command` runs, detached from the caller's terminal.
///
/// A process started on Windows inherits every handle of its parent that is
/// marked inheritable, whatever the child's own standard streams are. The
/// caller's are, when a shell or another program handed it pipes, and a
/// daemon holding their write ends would keep whoever reads them from ever
/// seeing them close. So this marks the caller's own standard streams not
/// inheritable, for good: a child that should share them still gets them,
/// because `std` passes it a duplicate.
pub(in crate::daemon) fn spawn_detached(
    command: &mut Command,
    paths: &DaemonPaths,
) -> io::Result<()> {
    for stream in [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ] {
        // SAFETY: the call takes no pointers and fails on a handle that is
        // not open, as when the process has no such stream. A stream it
        // could not change stays as inheritable as it was.
        unsafe { SetHandleInformation(stream as HANDLE, HANDLE_FLAG_INHERIT, 0) };
    }
    command
        // Its own process group, so Ctrl+C in the caller's console does not
        // reach the daemon, and a console of its own with no window, which
        // the console programs its sessions run share instead of each
        // opening one.
        .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
        // Not the caller's directory, which the daemon would otherwise
        // hold for its whole life (it could not be renamed or removed). It
        // opens each session in that session's own workspace.
        .current_dir(&paths.home);
    // A process that exits leaves nothing to reap on Windows.
    command.spawn().map(drop)
}

/// Windows has one kind of login session.
pub(crate) fn login_session() -> Option<LoginSession> {
    None
}

/// Windows has one kind of login session.
pub(crate) fn session_of_new_daemon() -> Option<LoginSession> {
    None
}

/// The pipe a daemon is asked to stop through: any connection to it is the
/// request. It is named after the daemon's own pipe, and as private.
fn stop_pipe(paths: &DaemonPaths) -> OsString {
    let mut name = paths.socket.clone().into_os_string();
    name.push("-stop");
    name
}

/// Asks the daemon of `paths` to stop by connecting to its stop pipe, which
/// triggers the same graceful shutdown as a stop request. Windows has no
/// signal to send a process, so `pid` is not what finds it.
pub(in crate::daemon) fn request_stop(paths: &DaemonPaths, _pid: u32) -> io::Result<()> {
    let pipe = stop_pipe(paths);
    match pipe::probe(&pipe)? {
        Opened::Client(_) => Ok(()),
        Opened::Missing => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "the rho daemon is not listening for a stop on {}",
                pipe.display()
            ),
        )),
        // Someone else is asking right now, which stops it as well.
        Opened::Busy => Ok(()),
        Opened::Foreign => Err(pipe::foreign(&pipe)),
    }
}

/// The requests to stop that reach a daemon outside the protocol: a
/// connection to its stop pipe, and Ctrl+C or Ctrl+Break in the console of
/// one run by hand. Listen before the daemon is observable; a request that
/// arrives between `listen` and `recv` is still delivered to `recv`.
pub struct StopRequests {
    /// `None` once the pipe failed; the console events still stop the
    /// daemon.
    pipe: Option<PipeServer>,
    ctrl_c: CtrlC,
    ctrl_break: CtrlBreak,
}

impl StopRequests {
    pub fn listen(paths: &DaemonPaths) -> io::Result<Self> {
        Ok(Self {
            pipe: Some(PipeServer::create(&stop_pipe(paths))?),
            ctrl_c: ctrl_c()?,
            ctrl_break: ctrl_break()?,
        })
    }

    /// The name of the next request to stop.
    pub async fn recv(&mut self) -> &'static str {
        loop {
            let asked = async {
                match &self.pipe {
                    Some(pipe) => pipe.connected().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                asked = asked => match asked {
                    Ok(()) => {
                        // The connection alone is the request, whatever
                        // comes of listening for another.
                        let taken = self.pipe.as_mut().map(PipeServer::take_connected);
                        if let Some(Err(error)) = taken {
                            tracing::warn!(target: "rho_coding_agent::daemon::platform::windows::process", %error, "the stop pipe failed after this stop request; only the console asks this daemon again");
                            self.pipe = None;
                        }
                        return "stop request";
                    }
                    Err(error) => {
                        tracing::warn!(target: "rho_coding_agent::daemon::platform::windows::process", %error, "the stop pipe failed; only a protocol request or the console stops this daemon now");
                        self.pipe = None;
                    }
                },
                _ = self.ctrl_c.recv() => return "Ctrl+C",
                _ = self.ctrl_break.recv() => return "Ctrl+Break",
            }
        }
    }

    /// Lets the console's events end this process, as they do one that never
    /// listened. Nothing to do here: tokio passes on what nobody receives.
    pub fn end_the_process() {}
}

/// Windows has no systemd journal, so stderr is never its stream.
pub fn stderr_is_journal_stream(_stream: &OsStr) -> bool {
    false
}

/// The longest path Windows names, an extended-length one, in UTF-16 units
/// with its terminator (Naming Files, Paths, and Namespaces).
const IMAGE_NAME_MAX_UNITS: usize = 32_768;

/// How long [`end_process`] waits for the process it ended to be gone.
//
// Tripwire, not measured (no Windows here): `TerminateProcess` only starts
// the teardown, which takes as long as closing the process's handles.
const END_TIMEOUT: Duration = Duration::from_secs(5);

/// Opens process `pid` with `access`; `None` when no process has that pid.
fn open_process(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> io::Result<Option<OwnedHandle>> {
    // SAFETY: the call takes no pointers.
    let process = unsafe {
        OpenProcess(access, /*bInheritHandle*/ 0, pid)
    };
    if process.is_null() {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    // SAFETY: `process` is the handle `OpenProcess` just returned, owned
    // here alone and closed once, on drop.
    Ok(Some(unsafe { OwnedHandle::from_raw_handle(process) }))
}

/// Whether `process`, open with the right to wait for it, has exited.
fn exited(process: &OwnedHandle) -> bool {
    // SAFETY: `process` is open with the right to wait for it; the wait
    // returns at once.
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_OBJECT_0 }
}

/// The executable `process` runs, by its full path.
fn image(process: &OwnedHandle) -> io::Result<PathBuf> {
    let mut name = vec![0_u16; IMAGE_NAME_MAX_UNITS];
    let mut length = u32::try_from(name.len()).unwrap_or(u32::MAX);
    // SAFETY: `name` holds `length` u16s, which the call fills and shortens
    // `length` to; `process` is open with the right to ask.
    let named = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            name.as_mut_ptr(),
            &mut length,
        )
    };
    if named == 0 {
        return Err(io::Error::last_os_error());
    }
    name.truncate(length as usize);
    Ok(PathBuf::from(OsString::from_wide(&name)))
}

/// The executable process `pid` runs; `None` when it is gone, or another
/// user's, which this user may not ask about.
pub fn process_image(pid: u32) -> Option<PathBuf> {
    image(&open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()??).ok()
}

/// Ends process `pid` when `ends` accepts the executable it runs, and waits
/// until it is gone, so what it held, as a port, is free. Ends nothing when
/// no process has that pid, it exited, this user may not even ask what
/// it runs (another user's or the system's), or it runs an executable
/// `ends` refuses, as a pid the OS gave to another program would. The first
/// handle stays open to the end, so the pid cannot pass on in between and
/// the second open, to end it, reaches the same process.
pub fn end_process(pid: u32, ends: &dyn Fn(&Path) -> bool) -> io::Result<()> {
    let process = match open_process(pid, PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION) {
        Ok(Some(process)) => process,
        Ok(None) => return Ok(()),
        Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => return Ok(()),
        Err(error) => return Err(error),
    };
    let image = match image(&process) {
        Ok(image) => image,
        Err(_) if exited(&process) => return Ok(()),
        Err(error) => return Err(error),
    };
    if !ends(&image) {
        return Ok(());
    }
    // Never `None` while `process` holds the pid.
    let Some(terminate) = open_process(pid, PROCESS_TERMINATE)? else {
        return Ok(());
    };
    // SAFETY: `terminate` is open with the right to terminate it.
    if unsafe { TerminateProcess(terminate.as_raw_handle(), 1) } == 0 {
        let error = io::Error::last_os_error();
        // Refused only because it exited meanwhile is what was asked.
        if !exited(&process) {
            return Err(error);
        }
    }
    let started = Instant::now();
    // SAFETY: `process` is open with the right to wait for it.
    match unsafe { WaitForSingleObject(process.as_raw_handle(), END_TIMEOUT.as_millis() as u32) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "pid {pid} still ran END_TIMEOUT ({END_TIMEOUT:?}; waited {:?}) after it was ended",
                started.elapsed()
            ),
        )),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
