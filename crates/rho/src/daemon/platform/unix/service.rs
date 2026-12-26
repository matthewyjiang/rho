//! Asking the service manager that runs a saved `rho mcp serve --http` or
//! `rho daemon serve --http` service to start or stop it: systemd's user
//! manager, or launchd on macOS; and finding the user's systemd manager
//! and running a request to a service manager, which `user_scope` shares.

use std::{
    ffi::{OsStr, OsString},
    io,
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use crate::daemon::{
    manager_request::{ask, tell},
    service::{Registration, ServiceManager},
};

/// How long a stop waits for launchd to finish tearing down an agent that
/// `launchctl bootout` already returned for.
//
// Tripwire, not measured (no macOS here): a teardown takes as long as the
// agent's exit, which for the bridge is its drain of open WebSockets.
const BOOTOUT_TIMEOUT: Duration = Duration::from_secs(10);

const BOOTOUT_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Where logind makes each user's runtime directory, named by uid.
const RUNTIME_DIRS: &str = "/run/user";

/// Stops the saved service `unit` and keeps its manager from starting it
/// again. Returns once the manager has let go of it, so its port is free
/// and it can be loaded again. The error carries what the manager printed,
/// as when no user manager answers in this login or the service was never
/// loaded.
pub(in crate::daemon) fn stop_service(manager: ServiceManager, unit: &str) -> io::Result<()> {
    match manager {
        ServiceManager::Systemd => {
            // `disable --now` waits for the stop job.
            run_manager_request(user_manager_request("systemctl").args(["disable", "--now", unit]))
        }
        ServiceManager::Launchd => {
            let target = format!("{}/{unit}", launchd_domain());
            bootout(&target, &|args| run_manager_command("launchctl", args))
        }
        ServiceManager::TaskScheduler => Err(no_task_scheduler()),
    }
}

/// Has the manager begin to stop the saved service `unit`, which stays
/// enabled. One that does not run is no error.
pub(in crate::daemon) fn pause_service(manager: ServiceManager, unit: &str) -> io::Result<()> {
    match manager {
        // Does not wait: the service gives up its address before it ends.
        ServiceManager::Systemd => {
            tell(user_manager_request("systemctl").args(["stop", "--no-block", unit]))
        }
        // Unloads it; launchd reads its file again at the next login.
        ServiceManager::Launchd => {
            let target = format!("{}/{unit}", launchd_domain());
            if run_manager_command("launchctl", &["print", &target]).is_err() {
                return Ok(());
            }
            bootout(&target, &|args| run_manager_command("launchctl", args))
        }
        ServiceManager::TaskScheduler => Err(no_task_scheduler()),
    }
}

/// Has the manager start the saved service `unit` at the next login or boot.
pub(in crate::daemon) fn enable_service(
    manager: ServiceManager,
    unit: &str,
    _definition: &Path,
) -> io::Result<()> {
    match manager {
        ServiceManager::Systemd => tell(user_manager_request("systemctl").args(["enable", unit])),
        // It loads every agent there is a file of.
        ServiceManager::Launchd => Ok(()),
        ServiceManager::TaskScheduler => Err(no_task_scheduler()),
    }
}

/// The user a scheduled task runs as, which only Windows has.
pub(crate) fn current_user_sid() -> io::Result<String> {
    Err(no_task_scheduler())
}

/// Why a scheduled task's definition, brought from a Windows machine, has
/// nothing here to run it.
fn no_task_scheduler() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "Task Scheduler runs only on Windows",
    )
}

/// Has launchd stop and unload the agent `target` (`<domain>/<label>`),
/// asking it through `launchctl`, which runs one `launchctl` command.
/// Returns once launchd has let go of it.
pub(super) fn bootout(
    target: &str,
    launchctl: &dyn Fn(&[&str]) -> io::Result<()>,
) -> io::Result<()> {
    launchctl(&["bootout", target])?;
    // `bootout` returns before launchd has torn the agent down; until then
    // its port is taken and `bootstrap` fails ("5: Input/output error").
    // `print` fails once the agent is gone.
    wait_until_gone(
        || launchctl(&["print", target]).is_err(),
        BOOTOUT_TIMEOUT,
        BOOTOUT_POLL_INTERVAL,
    )
    .map_err(|waited| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "launchd still had {target} after BOOTOUT_TIMEOUT ({BOOTOUT_TIMEOUT:?}; waited {waited:?})"
            ),
        )
    })
}

/// Polls `gone` every `interval` until it holds, or fails with how long it
/// waited once `timeout` has passed.
fn wait_until_gone(
    mut gone: impl FnMut() -> bool,
    timeout: Duration,
    interval: Duration,
) -> Result<(), Duration> {
    let started = Instant::now();
    loop {
        if gone() {
            return Ok(());
        }
        let waited = started.elapsed();
        if waited >= timeout {
            return Err(waited);
        }
        std::thread::sleep(interval);
    }
}

/// Has the manager read its definitions again, after one was written or
/// deleted, so it neither runs a stale copy nor lists a deleted one as
/// `not-found`.
pub(in crate::daemon) fn reload_services(manager: ServiceManager) -> io::Result<()> {
    match manager {
        ServiceManager::Systemd => {
            run_manager_request(user_manager_request("systemctl").arg("daemon-reload"))
        }
        // launchd reads an agent's file as `start_service` loads it.
        ServiceManager::Launchd => Ok(()),
        ServiceManager::TaskScheduler => Err(no_task_scheduler()),
    }
}

/// Starts the saved service `unit`, defined in `definition`, now and at
/// every login, unless it runs already. systemd and launchd read a
/// definition however recently written, once reloaded or loaded.
pub(in crate::daemon) fn start_service(
    manager: ServiceManager,
    unit: &str,
    definition: &Path,
    _registration: Registration,
) -> io::Result<()> {
    match manager {
        ServiceManager::Systemd => {
            run_manager_request(user_manager_request("systemctl").args(["enable", "--now", unit]))
        }
        ServiceManager::Launchd => {
            let target = format!("{}/{unit}", launchd_domain());
            // `print` succeeds only for a loaded agent; `kickstart` without
            // `-k` leaves a running one alone.
            if run_manager_command("launchctl", &["print", &target]).is_ok() {
                return run_manager_command("launchctl", &["kickstart", &target]);
            }
            let definition = definition.to_str().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a launchd agent path is not UTF-8",
                )
            })?;
            run_manager_command("launchctl", &["bootstrap", &launchd_domain(), definition])
        }
        ServiceManager::TaskScheduler => Err(no_task_scheduler()),
    }
}

/// Whether systemd keeps this user's services running while they are logged
/// out, and starts them at boot (linger). Changes nothing.
pub(crate) fn user_services_keep_running() -> io::Result<bool> {
    // SAFETY: getuid has no arguments or memory-safety preconditions.
    let uid = unsafe { libc::getuid() }.to_string();
    let output =
        ask(Command::new("loginctl").args(["show-user", &uid, "--property=Linger", "--value"]))?;
    Ok(output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "yes")
}

/// Turns that on ([`user_services_keep_running`]): `Ok(true)` when it was
/// already, `Ok(false)` when this call did.
pub(crate) fn keep_user_services_running() -> io::Result<bool> {
    if user_services_keep_running()? {
        return Ok(true);
    }
    // Without a password prompt: polkit lets a user turn it on for
    // themselves on most distributions, and refuses at once otherwise.
    run_manager_command("loginctl", &["--no-ask-password", "enable-linger"])?;
    Ok(false)
}

/// The launchd domain of this user's agents, their GUI login's.
pub(super) fn launchd_domain() -> String {
    // SAFETY: geteuid has no arguments or memory-safety preconditions.
    format!("gui/{}", unsafe { libc::geteuid() })
}

/// `program --user`, the start of a request to this user's systemd manager
/// through `systemctl` or `busctl`, in an environment that finds the
/// manager ([`find_user_manager`]).
pub(super) fn user_manager_request(program: &str) -> Command {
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

/// Runs `program` with `args`, a request to a service manager. The error
/// names the command and carries what it printed.
pub(super) fn run_manager_command(program: &str, args: &[&str]) -> io::Result<()> {
    run_manager_request(Command::new(program).args(args))
}

/// Runs `request`, as [`run_manager_command`] does, in the environment it
/// sets.
pub(super) fn run_manager_request(request: &mut Command) -> io::Result<()> {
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

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
