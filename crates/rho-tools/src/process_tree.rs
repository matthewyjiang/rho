//! Ending a child of this process with everything it started.
//!
//! Internal cross-crate support for Rho, not a supported downstream API.
//!
//! The child leads a process group
//! ([`start_new_session`](crate::process_session::start_new_session)), but
//! `timeout` and a shell's job control move what they start to groups of their
//! own. On Linux those are found through `/proc`, while every process between
//! them and the child still runs. One in a session of its own (`setsid`) is
//! left alone.

use libc::{c_int, pid_t};

/// Kills the child `leader` and what it started. Once `leader` was reaped, only
/// what is left of its own group.
pub fn kill(leader: pid_t) {
    // Stopped first, so that none starts a process the search then misses.
    signal(&groups(leader, libc::SIGSTOP), libc::SIGKILL);
}

/// Asks the child `leader` and what it started to end. Returns the groups
/// asked, since `leader`'s end cuts the way to them.
pub fn terminate(leader: pid_t) -> Vec<pid_t> {
    let groups = groups(leader, /*hold*/ 0);
    signal(&groups, libc::SIGTERM);
    groups
}

/// Sends `signal` to each of `groups`; signal 0 sends none.
pub fn signal(groups: &[pid_t], signal: c_int) {
    for group in groups {
        // SAFETY: `kill` takes no pointers. A negative pid names a group.
        unsafe { libc::kill(-group, signal) };
    }
}

#[cfg(not(target_os = "linux"))]
fn groups(leader: pid_t, _hold: c_int) -> Vec<pid_t> {
    vec![leader]
}

/// The groups of `leader` and of all below it, each sent `hold` once found.
#[cfg(target_os = "linux")]
fn groups(leader: pid_t, hold: c_int) -> Vec<pid_t> {
    let mut groups = vec![leader];
    signal(&groups, hold);
    // Once reaped, the child's pid can be a stranger's.
    let options = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
    let (pid, info) = (leader.unsigned_abs(), std::ptr::null_mut());
    // SAFETY: Linux takes a null `info`, and `WNOWAIT` leaves the child unreaped.
    let ours = unsafe { libc::waitid(libc::P_PID, pid, info, options) } == 0;
    let mut unread = if ours { vec![leader] } else { Vec::new() };
    while let Some(pid) = unread.pop() {
        for child in children(pid) {
            // SAFETY: these take plain integers.
            let (group, host_group, same_session) = unsafe {
                let same_session = libc::getsid(child) == libc::getsid(leader);
                (libc::getpgid(child), libc::getpgrp(), same_session)
            };
            if !same_session {
                continue;
            }
            // Never this process's own group, whichever of them joined it.
            if group > 1 && group != host_group && !groups.contains(&group) {
                groups.push(group);
                signal(&[group], hold);
            }
            unread.push(child);
        }
    }
    groups
}

/// The children of `pid`, which the kernel lists by the thread that started
/// them. None on a kernel built without the list (`CONFIG_PROC_CHILDREN`).
#[cfg(target_os = "linux")]
fn children(pid: pid_t) -> Vec<pid_t> {
    let threads = std::fs::read_dir(format!("/proc/{pid}/task"));
    let lists: String = (threads.into_iter().flatten().flatten())
        .filter_map(|thread| std::fs::read_to_string(thread.path().join("children")).ok())
        .collect();
    let pids = lists.split_whitespace();
    pids.filter_map(|pid| pid.parse().ok()).collect()
}
