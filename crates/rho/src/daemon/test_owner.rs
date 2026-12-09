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

use std::fs::File;

use tokio::sync::oneshot;

/// The lock file the sandbox's test holds exclusively while it runs. Set
/// by `rho-tui-pty`'s `IsolatedHome`, which cannot name this constant.
pub(crate) const VARIABLE: &str = "RHO_TEST_OWNER_LOCK";

/// Resolves once the test named in [`VARIABLE`] is gone; `None` when this
/// daemon has no owning test.
///
/// A lock file that cannot be opened is gone with its sandbox, and so is
/// the test that made it.
pub(crate) fn gone() -> Option<oneshot::Receiver<()>> {
    let lock = std::env::var_os(VARIABLE)?;
    let (gone, receiver) = oneshot::channel();
    // A thread of its own rather than `spawn_blocking`: it blocks for the
    // daemon's whole life, and the runtime's shutdown waits for blocking
    // tasks, while a process exits without waiting for its threads.
    std::thread::Builder::new()
        .name("rho-test-owner".to_owned())
        .spawn(move || {
            // Granted only once the test's exclusive lock is released.
            let _ = File::open(&lock).and_then(|file| fs2::FileExt::lock_shared(&file));
            let _ = gone.send(());
        })
        .inspect_err(|error| {
            tracing::warn!(%error, "could not watch for the end of the test that owns this daemon");
        })
        .ok()?;
    Some(receiver)
}
