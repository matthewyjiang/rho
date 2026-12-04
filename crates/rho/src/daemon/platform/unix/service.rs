//! Asking the service manager that runs a saved `rho mcp serve --http` or
//! `rho daemon serve --http` service to start or stop it: systemd's user
//! manager, or launchd on macOS; and running a request to a service
//! manager, which `user_scope` shares.

use std::{
    io,
    path::Path,
    process::{Command, Stdio},
};

use crate::daemon::service::ServiceManager;

/// Stops the saved service `unit` and keeps its manager from starting it again.
/// The error carries what the manager printed, as when no user manager
/// answers in this login or the service was never loaded.
pub(in crate::daemon) fn stop_service(manager: ServiceManager, unit: &str) -> io::Result<()> {
    let (program, args) = match manager {
        ServiceManager::Systemd => (
            "systemctl",
            vec![
                "--user".to_owned(),
                "disable".to_owned(),
                "--now".to_owned(),
                unit.to_owned(),
            ],
        ),
        ServiceManager::Launchd => (
            "launchctl",
            vec!["bootout".to_owned(), format!("{}/{unit}", launchd_domain())],
        ),
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run_manager_command(program, &args)
}

/// Has the manager read its definitions again, after one was written.
pub(in crate::daemon) fn reload_services(manager: ServiceManager) -> io::Result<()> {
    match manager {
        ServiceManager::Systemd => run_manager_command("systemctl", &["--user", "daemon-reload"]),
        // launchd reads an agent's file as `start_service` loads it.
        ServiceManager::Launchd => Ok(()),
    }
}

/// Starts the saved service `unit`, defined in `definition`, now and at
/// every login, unless it runs already.
pub(in crate::daemon) fn start_service(
    manager: ServiceManager,
    unit: &str,
    definition: &Path,
) -> io::Result<()> {
    match manager {
        ServiceManager::Systemd => {
            run_manager_command("systemctl", &["--user", "enable", "--now", unit])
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
    }
}

/// Has systemd keep this user's services running while they are logged
/// out, and start them at boot (linger): `Ok(true)` when it already did,
/// `Ok(false)` when this call turned it on.
pub(crate) fn keep_user_services_running() -> io::Result<bool> {
    // SAFETY: getuid has no arguments or memory-safety preconditions.
    let uid = unsafe { libc::getuid() }.to_string();
    let output = Command::new("loginctl")
        .args(["show-user", &uid, "--property=Linger", "--value"])
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "yes" {
        return Ok(true);
    }
    // Without a password prompt: polkit lets a user turn it on for
    // themselves on most distributions, and refuses at once otherwise.
    run_manager_command("loginctl", &["--no-ask-password", "enable-linger"])?;
    Ok(false)
}

/// The launchd domain of this user's agents.
fn launchd_domain() -> String {
    // SAFETY: geteuid has no arguments or memory-safety preconditions.
    format!("gui/{}", unsafe { libc::geteuid() })
}

/// Runs `program` with `args`, a request to a service manager. The error
/// names the command and carries what it printed.
pub(super) fn run_manager_command(program: &str, args: &[&str]) -> io::Result<()> {
    let ran = format!("{program} {}", args.join(" "));
    let output = Command::new(program)
        .args(args)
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
