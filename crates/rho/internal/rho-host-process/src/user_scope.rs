//! Requests to the user's service manager and transient systemd scopes.

use std::{
    ffi::{OsStr, OsString},
    io,
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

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

/// `program --user`, the start of a request to this user's systemd manager
/// through `systemctl` or `busctl`, in an environment that finds the
/// manager ([`find_user_manager`]).
pub fn user_manager_request(program: &str) -> Command {
    // SAFETY: geteuid has no arguments or memory-safety preconditions.
    let user = unsafe { libc::geteuid() };
    let mut request = Command::new(program);
    request.arg("--user");
    find_user_manager(&mut request, Path::new(RUNTIME_DIRS), user, |name| {
        std::env::var_os(name)
    });
    request
}

/// Has `request` look for the bus of `user`'s manager where logind puts it,
/// in the user's directory in `runtime_dirs`, when `env`, which it inherits,
/// names neither a bus nor a runtime directory, as over ssh or in a clean
/// environment. An empty variable names nothing. A directory that is not
/// the user's is never trusted to hold their bus.
fn find_user_manager(
    request: &mut Command,
    runtime_dirs: &Path,
    user: libc::uid_t,
    env: impl Fn(&str) -> Option<OsString>,
) {
    let mut named = false;
    for name in ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"] {
        if env(name).is_some_and(|value| !value.is_empty()) {
            named = true;
        } else {
            // `busctl` tries an empty bus address, and `systemctl` an empty
            // runtime directory, and fails even where the other is good.
            request.env_remove(name);
        }
    }
    if named {
        return;
    }
    let dir = runtime_dirs.join(user.to_string());
    if std::fs::symlink_metadata(&dir)
        .is_ok_and(|metadata| metadata.is_dir() && metadata.uid() == user)
    {
        request.env("XDG_RUNTIME_DIR", dir);
    }
}

/// Runs a manager request, including the command and stderr in any failure.
pub fn run_manager_request(request: &mut Command) -> io::Result<()> {
    let ran = std::iter::once(request.get_program())
        .chain(request.get_args())
        .map(OsStr::to_string_lossy)
        .collect::<Vec<_>>()
        .join(" ");
    let output = request
        .stdin(Stdio::null())
        .output()
        .map_err(|error| io::Error::new(error.kind(), format!("could not run `{ran}`: {error}")))?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "`{ran}` failed with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    )))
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
pub fn caller_slice(proc_self_cgroup: &str) -> Option<&str> {
    let components = unified_path(proc_self_cgroup)?
        .split('/')
        .skip_while(|component| !is_user_manager(component))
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

/// Whether a user's systemd manager runs in the control group `component`.
fn is_user_manager(component: &str) -> bool {
    component
        .strip_prefix("user@")
        .and_then(|rest| rest.strip_suffix(".service"))
        .is_some_and(|uid| !uid.is_empty() && uid.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The request to the user's manager to start `unit`, a scope in `slice`
/// holding `pid`, which it removes once the daemon exits.
fn scope_request(unit: &str, slice: &str, pid: u32, home: &Path) -> Command {
    let timeout = format!("--timeout={}", SCOPE_CALL_TIMEOUT.as_secs());
    let pid = pid.to_string();
    let description = format!("rho for {}", home.display());
    let mut request = user_manager_request("busctl");
    request.args([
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

/// Moves a still-unreaped child into a transient scope in the caller's slice.
pub fn move_to_scope(unit: &str, slice: &str, pid: u32, home: &Path) -> io::Result<()> {
    let mut request = scope_request(unit, slice, pid, home);
    run_manager_request(&mut request).and_then(|()| wait_until_moved(pid, unit))
}

#[cfg(test)]
#[path = "user_scope_tests.rs"]
mod tests;
