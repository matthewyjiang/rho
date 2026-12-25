//! Having systemd's user manager, or launchd on macOS, run rho's own service
//! (`crate::daemon::own_service`). Unlike the bridge's, it is never stopped
//! while the daemon may run in it.

use std::{io, path::Path, process::Command, time::SystemTime};

use super::service::{bootout, launchd_domain, user_manager_request};
use crate::daemon::{
    manager_request::{ask, tell},
    own_service::Daemon,
    service::{ServiceFiles, ServiceManager},
};

/// What runs a user's services here, or what is missing.
pub(in crate::daemon) fn service_manager() -> Result<ServiceManager, &'static str> {
    if cfg!(target_os = "macos") {
        Ok(ServiceManager::Launchd)
    // systemd's own test for having booted this machine (sd_booted(3)).
    } else if Path::new("/run/systemd/system").is_dir() {
        Ok(ServiceManager::Systemd)
    } else {
        Err("this system has no systemd")
    }
}

/// The login since which the manager starts a stopped daemon again by
/// itself: neither does, as a stopped daemon exits with success.
pub(in crate::daemon) fn login_restarting_services() -> Option<SystemTime> {
    None
}

/// A daemon's socket is free once it released its lock.
pub(in crate::daemon) fn wait_for_predecessor(_: u32) -> io::Result<()> {
    Ok(())
}

/// Has the service be disabled again, as a person had it. systemd's is once
/// unregistered.
pub(in crate::daemon) fn disable_own_service(files: &ServiceFiles) -> io::Result<()> {
    match files.manager {
        ServiceManager::Launchd => launchctl(&["disable", &launchd_target(files)]),
        ServiceManager::Systemd | ServiceManager::TaskScheduler => Ok(()),
    }
}

/// Whether the manager starts the saved service at login, as nobody
/// disabled it.
pub(in crate::daemon) fn own_service_enabled(files: &ServiceFiles) -> io::Result<bool> {
    match files.manager {
        ServiceManager::Systemd => Ok(!files.enabled_by.is_empty()),
        ServiceManager::Launchd => {
            let listed =
                ask(Command::new("launchctl").args(["print-disabled", &launchd_domain()]))?;
            Ok(!is_disabled(
                &String::from_utf8_lossy(&listed.stdout),
                &files.unit,
            ))
        }
        ServiceManager::TaskScheduler => Ok(false),
    }
}

/// Whether `launchctl print-disabled` lists the agent `label` as disabled:
/// `"<label>" => disabled`, or `=> true` before macOS 13.
fn is_disabled(listed: &str, label: &str) -> bool {
    listed.lines().any(|line| {
        line.trim()
            .strip_prefix(&format!("\"{label}\" => "))
            .is_some_and(|state| matches!(state, "disabled" | "true"))
    })
}

/// Has the manager start the service just saved at every login.
pub(in crate::daemon) fn register_own_service(files: &ServiceFiles) -> io::Result<()> {
    match files.manager {
        ServiceManager::Systemd => {
            tell(user_manager_request("systemctl").arg("daemon-reload"))?;
            tell(user_manager_request("systemctl").args(["enable", &files.unit]))
        }
        // launchd reads the file at login; this undoes a `disable`.
        ServiceManager::Launchd => launchctl(&["enable", &launchd_target(files)]),
        ServiceManager::TaskScheduler => Err(no_task_scheduler()),
    }
}

/// Starts the service, unless its process runs.
pub(in crate::daemon) fn start_own_service(files: &ServiceFiles) -> io::Result<()> {
    match files.manager {
        ServiceManager::Systemd => {
            tell(user_manager_request("systemctl").args(["start", &files.unit]))
        }
        ServiceManager::Launchd => {
            let target = launchd_target(files);
            // `print` succeeds only for a loaded agent.
            let printed = ask(Command::new("launchctl").args(["print", &target]))?;
            if printed.status.success() {
                if is_running(&String::from_utf8_lossy(&printed.stdout)) {
                    return Ok(());
                }
                // Loaded again rather than kickstarted, as `LaunchAgent`'s
                // start says.
                bootout(&target, &launchctl)?;
            }
            let definition = files.definition.to_str().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a launchd agent path is not UTF-8",
                )
            })?;
            launchctl(&["bootstrap", &launchd_domain(), definition])
        }
        ServiceManager::TaskScheduler => Err(no_task_scheduler()),
    }
}

/// Whether `launchctl print` of an agent shows its process.
fn is_running(printed: &str) -> bool {
    printed
        .lines()
        .any(|line| line.trim().strip_prefix("pid = ").is_some())
}

/// Ends the service's process and the manager's tries to start it.
pub(in crate::daemon) fn stop_own_service(files: &ServiceFiles) -> io::Result<()> {
    match files.manager {
        ServiceManager::Systemd => {
            tell(user_manager_request("systemctl").args(["stop", &files.unit]))
        }
        ServiceManager::Launchd => {
            let target = launchd_target(files);
            if launchctl(&["print", &target]).is_err() {
                return Ok(());
            }
            bootout(&target, &launchctl)
        }
        ServiceManager::TaskScheduler => Err(no_task_scheduler()),
    }
}

/// Has the manager no longer start the service, before its files go. Ends
/// its process only when that cannot be the daemon.
pub(in crate::daemon) fn unregister_own_service(
    files: &ServiceFiles,
    daemon: Daemon,
) -> io::Result<()> {
    match (files.manager, daemon) {
        (ServiceManager::Systemd, _) => {
            tell(user_manager_request("systemctl").args(["disable", &files.unit]))?;
        }
        // Nothing at login finds an agent whose file is gone.
        (ServiceManager::Launchd, _) => {}
        (ServiceManager::TaskScheduler, _) => return Err(no_task_scheduler()),
    }
    match daemon {
        Daemon::MayBeInService => Ok(()),
        Daemon::Elsewhere => stop_own_service(files),
    }
}

fn launchd_target(files: &ServiceFiles) -> String {
    format!("{}/{}", launchd_domain(), files.unit)
}

fn launchctl(args: &[&str]) -> io::Result<()> {
    tell(Command::new("launchctl").args(args))
}

fn no_task_scheduler() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "Task Scheduler runs only on Windows",
    )
}

#[cfg(test)]
#[path = "own_service_tests.rs"]
mod tests;
