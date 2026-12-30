//! The test that owns a daemon's rho home, in debug builds: a test sandbox
//! names a lock file its process holds for as long as it runs, and the
//! daemon stops once that lock is free.
//!
//! A daemon outlives the client that starts it on purpose, in its own
//! process group, so a test's own teardown is what stops it (the
//! `rho-tui-pty` crate's `IsolatedHome`). A test process that dies without
//! unwinding never runs that teardown: a killed or timed-out test run, or
//! a person stopping one. The kernel releases its locks however it dies,
//! so the lock is what tells its daemon, and each daemon that re-executes
//! in place, that nobody will stop it.

use std::{fs::File, io};

use tokio::sync::oneshot;

/// The lock file the sandbox's test holds exclusively while it runs. Set
/// by `rho-tui-pty`'s `IsolatedHome`, which cannot name this constant.
pub const VARIABLE: &str = "RHO_TEST_OWNER_LOCK";

/// Calls `stop` on the runtime once the test named in [`VARIABLE`] is gone;
/// does nothing when this daemon has no owning test.
///
/// A lock file that cannot be opened or locked is gone with its sandbox,
/// and so is the test that made it: a sandbox daemon errs on stopping.
pub fn stop_when_gone(stop: impl FnOnce() + Send + 'static) {
    let Some(lock) = std::env::var_os(VARIABLE) else {
        return;
    };
    let (gone, released) = oneshot::channel();
    // A thread of its own rather than `spawn_blocking`: it blocks for the
    // daemon's whole life, and the runtime's shutdown waits for blocking
    // tasks, while a process exits without waiting for its threads.
    let watching = std::thread::Builder::new()
        .name("rho-test-owner".to_owned())
        .spawn(move || {
            let _ = gone.send(File::open(&lock).and_then(|file| wait_for_shared_lock(&file)));
        });
    if let Err(error) = watching {
        tracing::warn!(target: "rho_coding_agent::daemon::test_owner", %error, "could not watch for the end of the test that owns this daemon");
        return;
    }
    tokio::spawn(async move {
        // A watcher that panicked tells nothing.
        let Ok(released) = released.await else {
            return;
        };
        if let Err(error) = released {
            tracing::debug!(target: "rho_coding_agent::daemon::test_owner", %error, "could not wait on the owning test's lock");
        }
        tracing::info!(target: "rho_coding_agent::daemon::test_owner", "the test that owns this daemon's home ended; shutting down");
        stop();
    });
}

/// Blocks until `file`'s shared lock is granted, which the test's exclusive
/// one refuses while the test runs. A signal that interrupts the wait is
/// not the test ending.
fn wait_for_shared_lock(file: &File) -> io::Result<()> {
    loop {
        match fs2::FileExt::lock_shared(file) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            locked => return locked,
        }
    }
}
