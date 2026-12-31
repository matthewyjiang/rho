//! The daemon as a process: how it is detached from the client that starts
//! it, which of that client's variables describe the machine, and how it is
//! asked to stop without a protocol request.

use std::{
    ffi::OsStr,
    io::{self, Write},
    os::{fd::AsFd, unix::fs::MetadataExt},
    process::Command,
    time::SystemTime,
};

use tokio::signal::unix::{signal, Signal, SignalKind};

use crate::daemon::paths::DaemonPaths;

/// Where the daemon's files are, who it runs as, and its locale. `RHO_HOME`
/// is not here: the spawner pins it to the resolved home.
pub(in crate::daemon) const MACHINE_VARIABLES: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    // The daemon's own executable lookups; a session's use its client's.
    "PATH",
    "TMPDIR",
    // What the client's loader found this executable's libraries with.
    "LD_LIBRARY_PATH",
    "DYLD_LIBRARY_PATH",
    // The socket's directory, which the client resolved its path from.
    "XDG_RUNTIME_DIR",
    rho_host_process::child_env::DAEMON_RUNTIME_ENV,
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
/// Variable names are case sensitive here.
pub(in crate::daemon) fn is_variable(name: &str, listed: &str) -> bool {
    name == listed
}

/// Starts the daemon `command` runs, detached from the caller's terminal
/// and, when the user's systemd manager runs the caller, from the caller's
/// unit ([`super::user_scope`]). On macOS a caller outside the user's GUI
/// login starts it in that login through the home's LaunchAgent instead,
/// when the user has one ([`super::gui_login`]), and as a child of its own
/// when launchd refuses. A child is reaped if it exits while the caller
/// still runs.
///
/// `command` must clear its environment and set every variable the daemon
/// gets, as the agent's definition holds only the variables set on it.
pub(in crate::daemon) fn spawn_detached(
    command: &mut Command,
    paths: &DaemonPaths,
) -> io::Result<()> {
    // Without the caller's terminal: its Ctrl+C and hangup do not reach the
    // daemon, and a daemon that has no terminal starts its own children
    // without forking itself. A session also keeps it running when the tool
    // whose command started it is ended.
    rho_tools::process_session::start_in_own_session(command);
    // Not the caller's directory, which the daemon would otherwise hold for
    // its whole life (blocking an unmount, say). It opens each session in
    // that session's own workspace.
    command.current_dir("/");
    #[cfg(target_os = "macos")]
    if let (super::gui_login::Placement::LaunchAgent, _) = super::gui_login::new_daemon_placement()
    {
        match super::launch_agent::start_in_gui_login(command, paths) {
            Ok(()) => return Ok(()),
            Err(error) => warn_in_daemon_log(
                paths,
                &format!(
                    "could not start the rho daemon in your GUI login through launchd, so it runs in this login, where it cannot use the login keychain: {error}"
                ),
            ),
        }
    }
    let mut child = command.spawn()?;
    // Before anyone reaps `child`, so its pid cannot name another process.
    super::user_scope::leave_caller_unit(child.id(), paths);
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Logs `warning` about placing the daemon to this process's log and to the
/// daemon's, which a client that logs nothing itself, such as `rho acp`
/// under an editor host, still leaves behind.
pub(super) fn warn_in_daemon_log(paths: &DaemonPaths, warning: &str) {
    tracing::warn!(target: "rho_coding_agent::daemon::platform::unix::process", "{warning}");
    let line = format!(
        "{}  WARN {}: {warning}\n",
        humantime::format_rfc3339_micros(SystemTime::now()),
        module_path!()
    );
    if let Err(error) = paths
        .open_log_file()
        .and_then(|mut log| log.write_all(line.as_bytes()))
    {
        tracing::warn!(target: "rho_coding_agent::daemon::platform::unix::process", %error, log_file = %paths.log_file.display(), "could not write to the rho daemon log");
    }
}

/// Sends SIGTERM to the daemon running as `pid`, which triggers the same
/// graceful shutdown as a stop request.
pub(in crate::daemon) fn request_stop(_paths: &DaemonPaths, pid: u32) -> io::Result<()> {
    let pid = libc::pid_t::try_from(pid)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    // SAFETY: `kill` takes no pointers and has no memory-safety preconditions.
    if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The requests to stop that reach a daemon outside the protocol: SIGINT
/// and SIGTERM. Listen before the daemon is observable; a signal that
/// arrives between `listen` and `recv` is still delivered to `recv`.
pub struct StopRequests {
    interrupt: Signal,
    terminate: Signal,
}

impl StopRequests {
    pub fn listen(_paths: &DaemonPaths) -> io::Result<Self> {
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    /// The name of the next request to stop.
    pub async fn recv(&mut self) -> &'static str {
        tokio::select! {
            _ = self.interrupt.recv() => "SIGINT",
            _ = self.terminate.recv() => "SIGTERM",
        }
    }

    /// Lets a signal that asked to stop end this process from now on, as it
    /// does one that never listened: with nobody receiving, tokio's handler,
    /// which stays installed, would swallow it.
    pub fn end_the_process() {
        for signal in [libc::SIGINT, libc::SIGTERM] {
            // SAFETY: the default action runs no code of this process.
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
    }
}

/// Whether stderr is the journal stream systemd describes in `JOURNAL_STREAM`
/// (`<device>:<inode>`). Per systemd.exec(5), the variable alone is not
/// enough: a child of a systemd service inherits it even when its stderr was
/// redirected elsewhere.
pub fn stderr_is_journal_stream(stream: &OsStr) -> bool {
    let Some((device, inode)) = stream.to_str().and_then(|value| value.split_once(':')) else {
        return false;
    };
    let (Ok(device), Ok(inode)) = (device.parse::<u64>(), inode.parse::<u64>()) else {
        return false;
    };
    io::stderr()
        .as_fd()
        .try_clone_to_owned()
        .and_then(|fd| std::fs::File::from(fd).metadata())
        .is_ok_and(|stderr| stderr.dev() == device && stderr.ino() == inode)
}

/// Ending a process by the executable it runs, which only Windows needs:
/// there stopping the bridge's task leaves running a bridge that took over
/// from it, where here stopping its service ends it.
pub fn end_process(_pid: u32, _ends: &dyn Fn(&std::path::Path) -> bool) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "ending a process by its executable runs only on Windows",
    ))
}
