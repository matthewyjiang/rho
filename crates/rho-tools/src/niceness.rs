//! The CPU priority of the commands agents run.
//!
//! Internal cross-crate support for Rho, not a supported downstream API.

/// Has `child`, just spawned as the leader of its process group, give way to
/// this process when the CPU is short, by a niceness 10 above its own. If
/// that fails, it runs as it is. A `pre_exec` hook instead would make std
/// fork this process. Does nothing on Windows.
pub fn give_way(child: &tokio::process::Child) {
    #[cfg(unix)]
    if let Some(group) = child.id() {
        // SAFETY: plain integers, and `child` is not reaped yet, so `group`
        // is no other's.
        unsafe {
            let own = libc::getpriority(libc::PRIO_PROCESS as _, 0);
            libc::setpriority(libc::PRIO_PGRP as _, group, own + 10);
        }
    }
    #[cfg(not(unix))]
    let _ = child;
}
