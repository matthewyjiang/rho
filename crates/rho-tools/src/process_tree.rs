//! Ending a child of this process with everything it started.
//!
//! Internal cross-crate support for Rho, not a supported downstream API.
//!
//! A child started with [`start_new_session`] leads a process group, which one
//! signal reaches. A program below it can move to a group of its own, as
//! `timeout` and a shell's job control do, so on Linux those are looked up
//! through `/proc` while the child, their way back to it, still runs. Two kinds
//! of process are left alone:
//!
//! - One in a session of its own (`setsid`), as a program that means to outlive
//!   its starter is.
//! - One in another group whose parents up to the child have ended: nothing
//!   ties it to the child any more.
//!
//! [`start_new_session`]: crate::process_session::start_new_session

use libc::pid_t;

use below::{find, Process};

/// Kills the child `leader` and what it started. Once `leader` was reaped, only
/// what is left of its own group.
pub fn kill(leader: pid_t) {
    kill_with(leader, &[]);
}

/// Asks the child `leader` and what it started to end, with SIGTERM.
pub fn terminate(leader: pid_t) -> Terminating {
    let (groups, members) = find(leader, &[], Hold::Running);
    signal(&groups, libc::SIGTERM);
    Terminating { leader, members }
}

/// A tree that was asked to end. Dropping it kills what is left, also of what
/// `leader`'s own end cut off from it.
#[must_use = "dropping it kills the tree at once"]
pub struct Terminating {
    leader: pid_t,
    members: Vec<Process>,
}

impl Drop for Terminating {
    fn drop(&mut self) {
        kill_with(self.leader, &self.members);
    }
}

fn kill_with(leader: pid_t, known: &[Process]) {
    let (groups, _) = find(leader, known, Hold::Stopped);
    signal(&groups, libc::SIGKILL);
}

fn signal(groups: &[pid_t], signal: libc::c_int) {
    for group in groups {
        // SAFETY: `kill` takes no pointers. A negative pid names a group.
        unsafe { libc::kill(-group, signal) };
    }
}

/// Whether the groups found run on while the search goes on.
#[derive(Clone, Copy)]
enum Hold {
    Running,
    /// Each is stopped before its members' children are read, so none can
    /// start a process the search then misses, or end and orphan one.
    Stopped,
}

#[cfg(target_os = "linux")]
#[path = "process_tree_linux.rs"]
mod below;

/// Elsewhere only the child's own group is known.
#[cfg(not(target_os = "linux"))]
mod below {
    pub(super) enum Process {}

    pub(super) fn find(
        leader: libc::pid_t,
        _known: &[Process],
        _hold: super::Hold,
    ) -> (Vec<libc::pid_t>, Vec<Process>) {
        (vec![leader], Vec::new())
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "process_tree_tests.rs"]
mod tests;
