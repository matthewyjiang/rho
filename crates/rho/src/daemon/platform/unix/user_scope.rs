//! Moving a daemon a client starts out of the client's systemd unit.
//!
//! A new process group does not leave a control group. A client the user's
//! systemd manager runs in a unit of its own, such as the transient scope
//! T3 Code starts each agent in, or a terminal's scope, would otherwise
//! leave the daemon in that unit: stopping the unit stops the daemon and
//! every session it serves, and the unit is charged for the memory of all
//! of them and their tools (#1685). So the daemon moves into a scope of its
//! own in the same slice, which keeps whatever limits the slice sets.
//!
//! Only a client under the user's manager (`user@<uid>.service`) is moved:
//! the manager cannot take a process from a unit of the system manager,
//! such as a login's `session-<n>.scope`. Where `/proc/self/cgroup` does
//! not exist, as on macOS, nothing is moved.
//!
//! A client can run in such a unit without the variables that name the
//! manager's bus, as one started with a clean environment does. The request
//! for the scope then looks for the bus where logind puts it
//! ([`manager_runtime_dir`]).

use std::{
    ffi::OsString,
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use super::service::run_manager_request;
use crate::daemon::paths::DaemonPaths;

/// How long the user's manager may take to answer the request for the
/// scope.
//
// Tripwire. Measured on a loaded 12-core host, 15 runs: the call took
// 4.3 to 5.6 ms. A manager that takes a second is wedged, and the client is
// waiting on it before it can reach the daemon at all.
const SCOPE_CALL_TIMEOUT: Duration = Duration::from_secs(1);

/// How long a client waits for systemd to move the daemon once it accepted
/// the scope.
//
// Tripwire. The call returns once systemd queued the scope's start job, not
// once it ran. Measured on the same host and runs: the move landed 1.5 ms
// after the call returned, 30 ms at most. A daemon serves no session
// before a client connects, so the wait only keeps the processes its first
// session starts out of the client's unit.
const MOVE_TIMEOUT: Duration = Duration::from_secs(1);

const MOVE_POLL_INTERVAL: Duration = Duration::from_millis(1);

/// Where logind makes each user's runtime directory, named by uid.
const RUNTIME_DIRS: &str = "/run/user";

/// Moves the daemon running as `pid` into a scope of its own, beside the
/// unit this process runs in, when that unit is the user's systemd
/// manager's. Blocks until systemd moved it, up to [`SCOPE_CALL_TIMEOUT`]
/// plus [`MOVE_TIMEOUT`]. A daemon whose move is not confirmed keeps
/// running, likely where it started, as it did before; why goes to the
/// daemon's log ([`super::process::warn_in_daemon_log`]).
///
/// `pid` must be a child this process has not reaped yet, so no other
/// process can have taken the pid by the time systemd moves it.
pub(super) fn leave_caller_unit(pid: u32, paths: &DaemonPaths) {
    let Ok(cgroup) = std::fs::read_to_string("/proc/self/cgroup") else {
        return;
    };
    let Some(slice) = caller_slice(&cgroup) else {
        return;
    };
    // SAFETY: geteuid has no arguments or memory-safety preconditions.
    let user = unsafe { libc::geteuid() };
    let runtime_dir = manager_runtime_dir(&cgroup, Path::new(RUNTIME_DIRS), user, |name| {
        std::env::var_os(name)
    });
    let unit = format!("rho-daemon-{pid}.scope");
    let mut request = scope_request(&unit, slice, pid, &paths.home, runtime_dir.as_deref());
    let moved = run_manager_request(&mut request).and_then(|()| wait_until_moved(pid, &unit));
    let Err(error) = moved else {
        tracing::debug!(%unit, slice, "moved the rho daemon into a scope of its own");
        return;
    };
    super::process::warn_in_daemon_log(
        paths,
        &format!(
            "could not confirm the rho daemon (pid {pid}) moved into {unit} in {slice}; \
             stopping the systemd unit of the client that started it may stop it: {error}"
        ),
    );
}

/// The path of the cgroup v2 hierarchy in the contents of a
/// `/proc/<pid>/cgroup` file: the `0::` line's.
fn unified_path(proc_cgroup: &str) -> Option<&str> {
    proc_cgroup
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
}

/// The slice holding the unit this process runs in, when the user's
/// systemd manager runs it, from the contents of `/proc/self/cgroup`. On
/// cgroup v2 that path runs through `user@<uid>.service`, then slices, then
/// the unit, then any control groups the unit made of its own.
fn caller_slice(proc_self_cgroup: &str) -> Option<&str> {
    let components = unified_path(proc_self_cgroup)?
        .split('/')
        .skip_while(|component| manager_uid(component).is_none())
        .skip(1);
    let mut slice = None;
    for component in components {
        if !component.ends_with(".slice") {
            // The first component that is no slice is the unit.
            return slice;
        }
        slice = Some(component);
    }
    None
}

/// The uid whose systemd manager runs in the control group `component`.
fn manager_uid(component: &str) -> Option<&str> {
    component
        .strip_prefix("user@")
        .and_then(|rest| rest.strip_suffix(".service"))
        .filter(|uid| !uid.is_empty() && uid.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The `XDG_RUNTIME_DIR` a request to the manager this process runs under,
/// from the contents of `/proc/self/cgroup`, needs to find its bus: the
/// manager's directory in `runtime_dirs`, if it is a directory of `user`'s.
/// `None` also when `env` names a bus or a runtime directory, which the
/// request then inherits.
fn manager_runtime_dir(
    proc_self_cgroup: &str,
    runtime_dirs: &Path,
    user: libc::uid_t,
    env: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    if ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"]
        .into_iter()
        .any(|name| env(name).is_some())
    {
        return None;
    }
    let uid = unified_path(proc_self_cgroup)?
        .split('/')
        .find_map(manager_uid)?;
    let dir = runtime_dirs.join(uid);
    let metadata = std::fs::symlink_metadata(&dir).ok()?;
    (metadata.is_dir() && metadata.uid() == user).then_some(dir)
}

/// The request to the user's manager to start `unit`, a scope in `slice`
/// holding `pid`, which it removes once the daemon exits. `runtime_dir` is
/// the request's `XDG_RUNTIME_DIR` when this process has none; the daemon's
/// environment, which places its socket, stays as the client gave it.
fn scope_request(
    unit: &str,
    slice: &str,
    pid: u32,
    home: &Path,
    runtime_dir: Option<&Path>,
) -> Command {
    let timeout = format!("--timeout={}", SCOPE_CALL_TIMEOUT.as_secs());
    let pid = pid.to_string();
    let description = format!("rho daemon for {}", home.display());
    let mut request = Command::new("busctl");
    request.args([
        "--user",
        &timeout,
        "call",
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "StartTransientUnit",
        "ssa(sv)a(sa(sv))",
        unit,
        "fail",
        "4",
        "PIDs",
        "au",
        "1",
        &pid,
        "Slice",
        "s",
        slice,
        "CollectMode",
        "s",
        "inactive-or-failed",
        "Description",
        "s",
        &description,
        "0",
    ]);
    if let Some(runtime_dir) = runtime_dir {
        request.env("XDG_RUNTIME_DIR", runtime_dir);
    }
    request
}

/// Waits until `pid` runs in `unit`, up to [`MOVE_TIMEOUT`].
fn wait_until_moved(pid: u32, unit: &str) -> io::Result<()> {
    let started = Instant::now();
    let cgroup = format!("/proc/{pid}/cgroup");
    loop {
        let current = std::fs::read_to_string(&cgroup)?;
        if unified_path(&current).and_then(|path| path.rsplit('/').next()) == Some(unit) {
            return Ok(());
        }
        let elapsed = started.elapsed();
        if elapsed >= MOVE_TIMEOUT {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("not in {unit} after MOVE_TIMEOUT ({MOVE_TIMEOUT:?}; waited {elapsed:?})"),
            ));
        }
        std::thread::sleep(MOVE_POLL_INTERVAL);
    }
}

#[cfg(test)]
#[path = "user_scope_tests.rs"]
mod tests;
