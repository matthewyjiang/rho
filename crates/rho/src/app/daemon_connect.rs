use std::path::PathBuf;

use rho_protocol::{ClientError, VersionMismatch};

use super::daemon_spawner::CheckedSpawner;
use crate::daemon::{self, ConnectAs, DaemonPaths, DAEMON_RESTART_TIMEOUT};

/// Why [`connect`] reached no daemon: the socket path is over the
/// platform's limit, the daemon could not start or did not accept
/// connections in time (the reason names its log file), or its protocol
/// is incompatible (the reason says which side to change and, for an older
/// daemon someone is using, what a restart would cost).
#[derive(Debug, thiserror::Error)]
#[error("could not reach the rho daemon: {reason}; see https://matthewyjiang.github.io/rho/daemon")]
pub(crate) struct Unreachable {
    reason: String,
    /// The handshake's failure, when a daemon was there but it failed.
    handshake: Option<Box<ClientError>>,
}

impl Unreachable {
    fn new(reason: String) -> Self {
        Self {
            reason,
            handshake: None,
        }
    }

    fn of_connect(error: daemon::ConnectError) -> Self {
        Self {
            reason: error.to_string(),
            handshake: error.into_handshake().map(Box::new),
        }
    }

    pub(super) fn of_spawn(error: daemon::SpawnError) -> Self {
        Self {
            reason: error.to_string(),
            handshake: error.into_handshake().map(Box::new),
        }
    }

    /// Whether a daemon runs that this build cannot talk to, so connecting
    /// again would fail the same.
    pub(crate) fn is_incompatible(&self) -> bool {
        self.handshake()
            .is_some_and(daemon::is_incompatible_handshake)
    }

    /// What failed, without how to look into it.
    pub(crate) fn reason(&self) -> &str {
        &self.reason
    }

    /// What the daemon said when it refused the handshake over its
    /// protocol version, if that is why it was not reached.
    pub(super) fn mismatch(&self) -> Option<VersionMismatch> {
        match self.handshake()? {
            ClientError::VersionMismatch(mismatch) => Some(*mismatch),
            _ => None,
        }
    }

    /// How the handshake with the daemon failed, if that is why it was not
    /// reached.
    pub(crate) fn handshake(&self) -> Option<&ClientError> {
        self.handshake.as_deref()
    }
}

/// Whether connecting may start the daemon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Reach {
    /// Start one when none runs, as the commands that are its clients do.
    #[default]
    StartIfNeeded,
    /// Only reach one already running, as an agent's `sessions` tool does:
    /// a tool call never starts a long-lived daemon on its own.
    Running,
}

/// Connects to this rho home's daemon, starting one when none runs, for
/// the commands that answer no session's requests: `rho run --detach`,
/// `rho login`, and `rho daemon start`.
pub(super) async fn connect() -> Result<daemon::Connection, Unreachable> {
    connect_with(Reach::StartIfNeeded, ConnectAs::Command).await
}

/// Opens a raw stream to this rho home's daemon without performing `rho/hello`,
/// starting the daemon from the rho at `executable` first if none is
/// running. Used by `rho daemon serve` so remote WebSocket clients complete
/// the handshake end-to-end with the daemon. A bridge that runs from a copy
/// passes the installed rho, so the daemon runs from a copy of its own.
pub(super) async fn connect_raw_or_start(executable: PathBuf) -> anyhow::Result<daemon::RawStream> {
    let paths = DaemonPaths::of_this_process()?;
    match daemon::connect_raw(&paths).await {
        Ok(stream) => return Ok(stream),
        Err(daemon::ConnectError::NotRunning) => {}
        Err(error) => return Err(error.into()),
    }
    // Ensure the daemon is running via the standard serialized spawn path,
    // then open a fresh unhandshaken stream for the remote client.
    drop(connect_starting(&paths, executable, ConnectAs::Command).await?);
    Ok(daemon::connect_raw(&paths).await?)
}

/// Connects to this rho home's daemon as `reach` allows, declaring what
/// `connect_as` does.
pub(super) async fn connect_with(
    reach: Reach,
    connect_as: ConnectAs,
) -> Result<daemon::Connection, Unreachable> {
    let paths =
        DaemonPaths::of_this_process().map_err(|error| Unreachable::new(format!("{error:#}")))?;
    if reach == Reach::Running {
        return daemon::connect(&paths, connect_as.hello())
            .await
            .map_err(Unreachable::of_connect);
    }
    let executable = std::env::current_exe()
        .map_err(|error| Unreachable::new(format!("could not find the rho executable: {error}")))?;
    connect_starting(&paths, executable, connect_as).await
}

/// Connects to the daemon at `paths`, declaring what `connect_as` does,
/// starting one from the rho at `executable` when none runs.
async fn connect_starting(
    paths: &DaemonPaths,
    executable: PathBuf,
    connect_as: ConnectAs,
) -> Result<daemon::Connection, Unreachable> {
    let run_from = daemon::RunFrom::of(&executable);
    let spawner = daemon::ProcessSpawner::new(executable, run_from);
    daemon::connect_or_spawn(paths, connect_as.hello(), &CheckedSpawner(spawner))
        .await
        .map_err(Unreachable::of_spawn)
}

/// Connects to this rho home's daemon once it answers again after a
/// restart in place, waiting up to [`DAEMON_RESTART_TIMEOUT`], declaring
/// what `connect_as` does. Never starts one.
pub(super) async fn connect_restarted(
    connect_as: ConnectAs,
) -> Result<daemon::Connection, Unreachable> {
    let paths =
        DaemonPaths::of_this_process().map_err(|error| Unreachable::new(format!("{error:#}")))?;
    match tokio::time::timeout(
        DAEMON_RESTART_TIMEOUT,
        daemon::connect_restarting(&paths, connect_as.hello()),
    )
    .await
    {
        Ok(connected) => connected.map_err(Unreachable::of_connect),
        Err(_elapsed) => Err(Unreachable::new(format!(
            "it did not answer within DAEMON_RESTART_TIMEOUT ({DAEMON_RESTART_TIMEOUT:?}) of restarting"
        ))),
    }
}
