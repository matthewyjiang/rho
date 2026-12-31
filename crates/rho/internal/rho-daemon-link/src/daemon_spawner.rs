//! How `rho` commands start the daemon.

use crate::daemon::{self, DaemonPaths};

/// Starts the daemon once this process's own credential store choice is one
/// rho knows. The daemon does not inherit `RHO_CREDENTIAL_STORE` (#1779),
/// but it refuses every session and sign-in of a client whose environment
/// names an unknown store, so a daemon is not started for one: the mistake
/// is reported here, at once. A client of a running daemon hears it from
/// that daemon at its first such request.
pub(super) struct CheckedSpawner(pub(super) daemon::ProcessSpawner);

impl daemon::DaemonSpawner for CheckedSpawner {
    fn check<'a>(&'a self, paths: &'a DaemonPaths) -> daemon::SpawnFuture<'a> {
        if let Err(error) = rho_sessions::credential_store::environment_backend() {
            let error = std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("RHO_CREDENTIAL_STORE in this environment: {error}"),
            );
            return Box::pin(std::future::ready(Err(error)));
        }
        self.0.check(paths)
    }

    fn spawn<'a>(&'a self, paths: &'a DaemonPaths) -> daemon::SpawnFuture<'a> {
        self.0.spawn(paths)
    }
}
