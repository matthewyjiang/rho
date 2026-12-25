//! Where the daemon keeps its socket, lock, info file, and log.
//!
//! Each rho home has one daemon, and every path below belongs to exactly one
//! home: the lock and info file live in the home itself, and the socket lives
//! in a runtime directory named after the home. So two homes never share a
//! daemon file, and the lock alone decides which daemon owns a home.

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use rho_protocol::DaemonEndpoint;

use super::platform::{self, DaemonPathError};

/// Every file the daemon and its clients use.
///
/// [`DaemonPaths::resolve`] is pure: it takes the home's canonical path from
/// [`real_home`] and lays the files out under it. Both directories must be
/// private:
/// [`DaemonPaths::prepare_runtime_dir`] and [`DaemonPaths::prepare_state_dir`]
/// create or verify them before anything is created inside.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DaemonPaths {
    /// The rho home's canonical path, which the rest lay out under.
    pub(crate) home: PathBuf,
    /// Holds the spawn lock and, where the endpoint is a file, the endpoint.
    /// `rho_protocol::DaemonEndpoint` decides where it is, as it does for
    /// every frontend.
    pub(crate) runtime_dir: PathBuf,
    /// What clients connect to.
    pub(crate) socket: PathBuf,
    /// `<rho home>/daemon`: the lock, the info file, and the daemon's own
    /// state, such as job records.
    pub(crate) state_dir: PathBuf,
    /// `<state dir>/daemon.lock`, held exclusively by the running daemon for
    /// its whole lifetime. It lives in the home, so daemons that resolve
    /// different runtime directories for one home (say, with different
    /// `XDG_RUNTIME_DIR`s) still exclude each other.
    pub(crate) lock: PathBuf,
    /// `<state dir>/daemon.json`: the JSON [`super::lock::DaemonRecord`]
    /// written after the socket is bound. It names the socket, so a daemon
    /// refused the lock can say where the running one listens.
    pub(crate) info_file: PathBuf,
    /// `<state dir>/reverse.key`: the key the running daemon takes reverse
    /// channels with (`super::reverse::ReverseKey`), which the bridge reads.
    pub(crate) reverse_key: PathBuf,
    pub(crate) log_file: PathBuf,
}

/// What [`DaemonPaths::inspect_socket`] found where the daemon listens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SocketFound {
    /// No daemon has bound a socket there, or its directory does not exist.
    Missing,
    /// A socket of this user's that nobody else can reach.
    Private,
}

/// `<rho home>/daemon`, the daemon's [`DaemonPaths::state_dir`].
pub(crate) fn state_dir(rho_home: &Path) -> PathBuf {
    rho_home.join("daemon")
}

impl DaemonPaths {
    /// A nested rho uses the serving daemon's runtime root without changing
    /// XDG_RUNTIME_DIR for the rest of the command. Empty selects the home
    /// fallback even when the prompting client has a runtime directory.
    pub(crate) const RUNTIME_ENV: &str = "RHO_DAEMON_RUNTIME_DIR";

    pub(crate) fn runtime_root(env: impl Fn(&str) -> Option<OsString>) -> Option<OsString> {
        env(Self::RUNTIME_ENV).or_else(|| env("XDG_RUNTIME_DIR"))
    }

    /// Lays out the daemon files for `rho_home`, the home's canonical path
    /// from [`real_home`]. `env` looks up the variables that place the
    /// endpoint; tests inject it instead of reading process env.
    pub(crate) fn resolve(
        rho_home: &Path,
        env: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Self, DaemonPathError> {
        let xdg_runtime_dir = Self::runtime_root(env).map(PathBuf::from);
        let endpoint = DaemonEndpoint::locate(rho_home, xdg_runtime_dir.as_deref())?;
        let state_dir = state_dir(rho_home);
        Ok(Self {
            lock: state_dir.join("daemon.lock"),
            info_file: state_dir.join("daemon.json"),
            reverse_key: state_dir.join("reverse.key"),
            log_file: rho_home.join("logs").join("daemon.log"),
            state_dir,
            socket: endpoint.socket,
            runtime_dir: endpoint.runtime_dir,
            home: rho_home.to_owned(),
        })
    }

    /// The daemon's paths for this process's rho home, placed by this
    /// process's environment.
    pub(crate) fn of_this_process() -> anyhow::Result<Self> {
        use anyhow::Context;

        let rho_home = crate::paths::rho_dir()?;
        let rho_home = real_home(&rho_home)
            .with_context(|| format!("could not resolve rho home {}", rho_home.display()))?;
        Ok(Self::resolve(&rho_home, |name| std::env::var_os(name))?)
    }

    /// `<state dir>/bin`: the copies of rho a daemon runs instead of the
    /// installed file, as it does for a Scoop install
    /// (`super::RunFrom::Copy`).
    pub(crate) fn copies_dir(&self) -> PathBuf {
        self.state_dir.join("bin")
    }

    /// `<state dir>/bridge-bin`: the copies of rho the bridge
    /// (`rho daemon serve --http`) runs instead of the installed file, as
    /// it does for a Scoop install. Apart from the daemon's, so staging one
    /// never removes a copy the other is about to run.
    pub(crate) fn bridge_copies_dir(&self) -> PathBuf {
        self.state_dir.join("bridge-bin")
    }

    /// `<state dir>/stopped`: says the daemon was asked to stop and stay
    /// stopped (`super::own_service`).
    pub(super) fn stop_marker(&self) -> PathBuf {
        self.state_dir.join("stopped")
    }

    /// `<state dir>/service.next`, held by the service's process while it
    /// waits for the running daemon to end.
    pub(super) fn successor_lock(&self) -> PathBuf {
        self.state_dir.join("service.next")
    }

    /// `<state dir>/service.next.pid`, on Windows: the process that holds
    /// [`Self::successor_lock`].
    #[cfg(windows)]
    pub(super) fn successor_pid(&self) -> PathBuf {
        self.state_dir.join("service.next.pid")
    }

    /// `<state dir>/service.lock`, held while rho's own service is changed.
    pub(super) fn service_lock(&self) -> PathBuf {
        self.state_dir.join("service.lock")
    }

    /// `<state dir>/replaced-services`: what rho knows of the services its
    /// own takes the place of (`super::replaced_services`).
    pub(super) fn replaced_services(&self) -> PathBuf {
        self.state_dir.join("replaced-services")
    }

    /// Creates the runtime directory, or verifies that an existing one is
    /// private to this user. Clients and the daemon both call this before
    /// touching the socket.
    pub(crate) fn prepare_runtime_dir(&self) -> Result<(), DaemonPathError> {
        platform::prepare_private_dir(&self.runtime_dir)
    }

    /// Creates the state directory, or verifies that an existing one is
    /// private to this user. Taking the daemon lock calls this first.
    pub(crate) fn prepare_state_dir(&self) -> Result<(), DaemonPathError> {
        platform::prepare_private_dir(&self.state_dir)
    }

    /// Verifies, creating and changing nothing, that the endpoint and the
    /// runtime directory are this user's and closed to everyone else, as
    /// [`DaemonPaths::prepare_runtime_dir`] and the daemon's bind leave
    /// them. `rho doctor` reports the result.
    pub(crate) fn inspect_socket(&self) -> Result<SocketFound, DaemonPathError> {
        platform::inspect_endpoint(self)
    }

    /// Creates the log directory and opens the log for appending, both
    /// private to this user.
    pub(crate) fn open_log_file(&self) -> io::Result<fs::File> {
        if let Some(dir) = self.log_file.parent() {
            platform::create_private_dir(dir)?;
        }
        platform::open_log_file(&self.log_file)
    }
}

/// Creates `rho_home`, private to this user, if it is missing, then returns
/// its canonical path, which is what [`DaemonPaths::resolve`] takes.
///
/// Every spelling of one home (relative, a trailing slash, `//`, `.`, `..`, a
/// symlink) shares the home's one lock, so it must also name the same socket.
/// Canonicalizing only after the home exists keeps that true for a daemon
/// that creates its home, and keeps two relative homes in different
/// directories apart.
pub(crate) fn real_home(rho_home: &Path) -> io::Result<PathBuf> {
    platform::create_private_dir(rho_home)?;
    fs::canonicalize(rho_home)
}
