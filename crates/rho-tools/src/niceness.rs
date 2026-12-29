//! The CPU priority of the commands agents run.
//!
//! Internal cross-crate support for Rho, not a supported downstream API.

use tokio::process::{Child, Command};

/// Spawn a process group leader at a niceness 10 above ours, best effort.
/// On Linux even descendants that immediately leave the group inherit it.
/// Other Unix systems (and Linux if the thread can't start) adjust the group
/// after spawn, which can miss those descendants. Windows spawns as usual.
pub fn spawn(command: &mut Command) -> std::io::Result<Child> {
    #[cfg(target_os = "linux")]
    let runtime = tokio::runtime::Handle::current();
    #[cfg(target_os = "linux")]
    if let Some(result) = std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .spawn_scoped(scope, || {
                let _guard = runtime.enter();
                // Linux niceness is per thread. We can't restore it without
                // privilege, and a pre_exec hook would fork the whole daemon.
                // SAFETY: nice takes an integer and affects only this thread.
                unsafe { libc::nice(10) };
                command.spawn()
            })
            .ok()?;
        Some(thread.join().expect("command spawn thread panicked"))
    }) {
        return result;
    }

    let child = command.spawn()?;
    #[cfg(unix)]
    if let Some(group) = child.id() {
        // SAFETY: plain integers, and `child` is not reaped yet, so `group`
        // is no other's.
        unsafe {
            let own = libc::getpriority(libc::PRIO_PROCESS as _, 0);
            libc::setpriority(libc::PRIO_PGRP as _, group, own + 10);
        }
    }
    Ok(child)
}
