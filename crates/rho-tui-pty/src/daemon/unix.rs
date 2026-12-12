//! The Unix daemon as the harness reaches it: a socket file under
//! `$XDG_RUNTIME_DIR`, and signals.

use std::{fs, path::PathBuf};

use super::{fail_teardown, poll_until, DAEMON_TEARDOWN_TIMEOUT};
use crate::env::IsolatedHome;

/// The socket file, `run/rho/<id>/daemon.sock`: the sandbox's one rho home
/// has one id, which rho derives from the home's canonical path.
pub(super) fn socket(home: &IsolatedHome) -> Option<PathBuf> {
    fs::read_dir(home.path().join("run/rho"))
        .ok()?
        .flatten()
        .map(|runtime_dir| runtime_dir.path().join("daemon.sock"))
        .find(|socket| socket.exists())
}

fn pid_of(pid: u32) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pid).ok()
}

/// Sends the recorded daemon SIGTERM. Refused (ESRCH, or EPERM once another
/// user's process has the pid) when the record is stale.
pub(super) fn ask_to_stop(_home: &IsolatedHome, pid: u32) -> bool {
    // SAFETY: `kill` takes no pointers and has no memory-safety
    // preconditions.
    pid_of(pid).is_some_and(|pid| unsafe { libc::kill(pid, libc::SIGTERM) } == 0)
}

/// Sends `pid` SIGKILL.
pub(super) fn kill(pid: u32) {
    if let Some(pid) = pid_of(pid) {
        // SAFETY: as in `ask_to_stop`.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
}

/// Reaps `pid` if it is this process's child (a daemon a test spawned
/// itself), which would otherwise stay a zombie until the test binary
/// exits. Anyone else's pid fails `waitpid` with ECHILD at once.
///
/// It does not block: the daemon releases its lock when its run returns,
/// and the async runtime then shuts down before the process exits, which
/// a stuck blocking task could hold up for good.
pub(super) fn reap(pid: u32, #[cfg(target_os = "macos")] mut trace: super::observe::Trace) {
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;
    use std::time::Instant;

    let Some(pid) = pid_of(pid) else {
        return;
    };
    let released = Instant::now();
    let mut status = 0;
    let mut waited = 0;
    let mut polls = 0_u32;
    let mut last = released.elapsed();
    let mut longest = last;
    let mut returned = last;
    let finished = || {
        polls += 1;
        #[cfg(target_os = "macos")]
        if polls.is_power_of_two() {
            trace.sample(pid as u32, "before wait");
        }
        last = released.elapsed();
        longest = longest.max(last - returned);
        // SAFETY: status is writable and WNOHANG never blocks.
        waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        returned = released.elapsed();
        waited != 0
    };
    let complete = poll_until(DAEMON_TEARDOWN_TIMEOUT, finished);
    let decided = released.elapsed();
    let wait_error = (waited < 0).then(std::io::Error::last_os_error);
    #[cfg(target_os = "macos")]
    trace.sample(
        pid as u32,
        if complete {
            "complete"
        } else {
            "before SIGKILL"
        },
    );
    let kill = if complete {
        None
    } else {
        // SAFETY: positive child pid and writable status as above.
        let result = unsafe { libc::kill(pid, libc::SIGKILL) };
        let error = (result < 0).then(std::io::Error::last_os_error);
        // SAFETY: wait on this specific child with a valid status pointer.
        waited = unsafe { libc::waitpid(pid, &mut status, 0) };
        let reap_error = (waited < 0).then(std::io::Error::last_os_error);
        Some((result, error, reap_error))
    };
    let reaped = released.elapsed();
    #[cfg(target_os = "macos")]
    {
        trace.sample(pid as u32, "after wait");
        trace.report();
    }
    let outcome = (waited == pid).then(|| ExitStatus::from_raw(status));
    #[cfg(target_os = "macos")]
    if std::thread::current().name()
        == Some("mcp::answer::an_mcp_host_answers_a_persons_sessions_question")
    {
        eprintln!("MCP_DIAG reap polls={polls} longest_gap={longest:?} last_wait={last:?}..{returned:?} decided={decided:?} forced={} child={} status={outcome:?} reaped={reaped:?}", kill.is_some(), waited == pid);
    }
    eprintln!("pid={pid} since lock free: polls={polls} longest_gap={longest:?} last_wait={last:?}..{returned:?} decided={decided:?} wait_error={wait_error:?} kill={kill:?} final_wait={waited} status={outcome:?} at={reaped:?}");
    if !complete {
        fail_teardown(&format!(
            "rho daemon (pid {pid}) released its lock but had not exited DAEMON_TEARDOWN_TIMEOUT ({DAEMON_TEARDOWN_TIMEOUT:?}) later"
        ));
    }
}

#[cfg(test)]
#[path = "unix_tests.rs"]
mod tests;
