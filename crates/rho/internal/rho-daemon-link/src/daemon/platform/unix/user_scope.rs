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
//! ([`rho_host_process::user_scope::user_manager_request`]); the daemon's own environment, which places
//! its socket, stays as the client gave it. The manager asked is that of
//! the user the client runs as, also in a unit of another user's manager,
//! as under `sudo -u`.

use rho_host_process::user_scope::{caller_slice, move_to_scope};

use crate::daemon::paths::DaemonPaths;

/// Moves the daemon running as `pid` into a scope of its own, beside the
/// unit this process runs in, when that unit is the user's systemd
/// manager's. Blocks until systemd moved it, up to `SCOPE_CALL_TIMEOUT`
/// plus `MOVE_TIMEOUT`. A daemon whose move is not confirmed keeps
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
    let unit = format!("rho-daemon-{pid}.scope");
    let moved = move_to_scope(&unit, slice, pid, &paths.home);
    let Err(error) = moved else {
        tracing::debug!(target: "rho_coding_agent::daemon::platform::unix::user_scope", %unit, slice, "moved the rho daemon into a scope of its own");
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
