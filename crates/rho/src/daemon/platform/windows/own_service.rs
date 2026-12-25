//! Having Task Scheduler run rho's own service (`crate::daemon::own_service`)
//! through `schtasks`, as `service` does for the bridge's. The task's process
//! may be the daemon, so nothing here ends it while one runs.

use std::{
    fs, io,
    os::windows::process::CommandExt as _,
    process::Command,
    ptr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Security::{
        Authentication::Identity::{
            LsaFreeReturnBuffer, LsaGetLogonSessionData, LsaNtStatusToWinError,
            SECURITY_LOGON_SESSION_DATA,
        },
        GetTokenInformation, TokenStatistics, TOKEN_QUERY, TOKEN_STATISTICS,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken, CREATE_NO_WINDOW},
};

use super::service::task_path;
use crate::daemon::{
    executable_copy::runs_rho,
    manager_request::{ask, tell},
    own_service::{successor_waits, Daemon},
    service::{ServiceFiles, ServiceManager},
    DaemonPaths,
};

pub(in crate::daemon) fn service_manager() -> Result<ServiceManager, &'static str> {
    Ok(ServiceManager::TaskScheduler)
}

/// When this user logged in: until they log out, the task starts a stopped
/// daemon again every minute.
pub(in crate::daemon) fn login_restarting_services() -> Option<SystemTime> {
    logon_time()
        .inspect_err(|error| tracing::warn!(%error, "could not read when this user logged in"))
        .ok()
}

/// Task Scheduler does not say which task started a process.
pub(in crate::daemon) fn unit_that_started(_: u32) -> Option<String> {
    None
}

fn logon_time() -> io::Result<SystemTime> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: `GetCurrentProcess` returns a pseudo handle that needs no
    // closing, and `token` is a valid place for the handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut statistics = TOKEN_STATISTICS::default();
    let mut len = 0;
    // SAFETY: `statistics` is writable for the size passed, which is what
    // `TokenStatistics` fills.
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenStatistics,
            ptr::from_mut(&mut statistics).cast(),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut len,
        )
    };
    let error = io::Error::last_os_error();
    // SAFETY: `token` is the open handle `OpenProcessToken` returned.
    unsafe { CloseHandle(token) };
    if read == 0 {
        return Err(error);
    }
    let mut session: *mut SECURITY_LOGON_SESSION_DATA = ptr::null_mut();
    // SAFETY: both pointers are valid for the call, which a user may make
    // for their own logon session.
    let status = unsafe { LsaGetLogonSessionData(&statistics.AuthenticationId, &mut session) };
    if status != 0 || session.is_null() {
        // SAFETY: the call takes no pointers.
        let code = unsafe { LsaNtStatusToWinError(status) };
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    // SAFETY: the call succeeded, so `session` points to its data until it
    // is freed, once, right after.
    let ticks = unsafe {
        let ticks = (*session).LogonTime;
        LsaFreeReturnBuffer(session.cast());
        ticks
    };
    // 100 ns since 1601, which is 11,644,473,600 s before 1970.
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    let since_1970 = u64::try_from(ticks)
        .unwrap_or_default()
        .saturating_sub(UNIX_EPOCH_TICKS);
    Ok(UNIX_EPOCH + Duration::from_micros(since_1970 / 10))
}

/// Waits until the daemon that was `pid`, which released its lock, has
/// exited: its pipes stay open until then.
pub(in crate::daemon) fn wait_for_predecessor(pid: u32) -> io::Result<()> {
    super::restart::wait_for_exit(pid)
}

/// Has the service be disabled again, as a person had it: it reads so
/// without its task.
pub(in crate::daemon) fn disable_own_service(_: &ServiceFiles) -> io::Result<()> {
    Ok(())
}

/// Whether the task is registered and nobody disabled it.
pub(in crate::daemon) fn own_service_enabled(files: &ServiceFiles) -> io::Result<bool> {
    let shown = ask(&mut schtasks(&[
        "/query",
        "/tn",
        &task_path(&files.unit),
        "/xml",
    ]))?;
    // Task Scheduler writes the element only for what is disabled, or as
    // rho's own triggers have it, enabled.
    Ok(shown.status.success() && !task_xml(&shown.stdout).contains("<Enabled>false</Enabled>"))
}

/// A task's XML as `schtasks` printed it: in UTF-16, with or without a byte
/// order mark, or in the console's code page.
fn task_xml(printed: &[u8]) -> String {
    let marked = printed.strip_prefix(&[0xFF, 0xFE]);
    if marked.is_none() && printed.get(1) != Some(&0) {
        return String::from_utf8_lossy(printed).into_owned();
    }
    let units: Vec<u16> = marked
        .unwrap_or(printed)
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Registers the task from the definition just saved, and ends a process of
/// it that waits for a daemon elsewhere, which would go on with the rho it
/// was started from. Registering a task starts it, so that one ends first.
pub(in crate::daemon) fn register_own_service(
    files: &ServiceFiles,
    paths: &DaemonPaths,
    daemon: Daemon,
) -> io::Result<()> {
    match daemon {
        Daemon::MayBeInService => {}
        Daemon::Elsewhere => {
            stop_own_service(files)?;
            end_waiting(paths)?;
        }
    }
    let definition = files.definition.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a task definition's path is not UTF-8",
        )
    })?;
    tell(&mut schtasks(&[
        "/create",
        "/tn",
        &task_path(&files.unit),
        "/xml",
        definition,
        "/f",
    ]))
}

/// Runs the task, which its `IgnoreNew` makes a no-op while it runs.
pub(in crate::daemon) fn start_own_service(files: &ServiceFiles) -> io::Result<()> {
    tell(&mut schtasks(&["/run", "/tn", &task_path(&files.unit)]))
}

/// Ends the task's `conhost`. The rho it ran goes on; [`end_waiting`] ends
/// one that waits. The task's next run is what the stop marker is for.
pub(in crate::daemon) fn stop_own_service(files: &ServiceFiles) -> io::Result<()> {
    // Fails for a task that does not run, which is what this asks for.
    ask(&mut schtasks(&["/end", "/tn", &task_path(&files.unit)])).map(drop)
}

/// Deletes the task, ending its processes only when none can be the daemon.
pub(in crate::daemon) fn unregister_own_service(
    files: &ServiceFiles,
    paths: &DaemonPaths,
    daemon: Daemon,
) -> io::Result<()> {
    match daemon {
        Daemon::MayBeInService => {}
        Daemon::Elsewhere => stop_own_service(files)?,
    }
    let task = task_path(&files.unit);
    if ask(&mut schtasks(&["/query", "/tn", &task]))?
        .status
        .success()
    {
        tell(&mut schtasks(&["/delete", "/tn", &task, "/f"]))?;
    }
    match daemon {
        Daemon::MayBeInService => Ok(()),
        // Last, as the task may start one until it is gone.
        Daemon::Elsewhere => end_waiting(paths),
    }
}

/// Records this process, which holds the successor's lock, as the one that
/// waits, for [`end_waiting`]. In a file of its own: the lock keeps others
/// from reading the file it is on.
pub(in crate::daemon) fn record_waiting(paths: &DaemonPaths) {
    let path = paths.successor_pid();
    if let Err(error) = fs::write(&path, std::process::id().to_string()) {
        tracing::warn!(%error, "could not record which process waits for the daemon");
        // It would name an earlier one.
        let _ = fs::remove_file(&path);
    }
}

/// Ends the process that waits for the running daemon to end. One that only
/// just started, and does not wait yet, is missed.
fn end_waiting(paths: &DaemonPaths) -> io::Result<()> {
    if !successor_waits(paths) {
        return Ok(());
    }
    let pid = fs::read_to_string(paths.successor_pid()).ok();
    let Some(pid) = pid.and_then(|pid| pid.parse().ok()) else {
        return Ok(());
    };
    // Another program may have the pid by now.
    let copies = paths.copies_dir();
    super::process::end_process(pid, &|image| runs_rho(image, &copies))
}

fn schtasks(args: &[&str]) -> Command {
    let mut request = Command::new("schtasks");
    // A daemon has no console window to lend it.
    request.args(args).creation_flags(CREATE_NO_WINDOW);
    request
}
