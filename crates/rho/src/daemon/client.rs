//! Connecting to a running daemon.

use std::{io, path::PathBuf, time::Duration};

use super::{
    paths::DaemonPaths,
    platform::{self, Stream},
    served_here,
};
use rho_protocol::{
    Client, ClientError, ClientHello, ClientInfo, HandshakeOptions, HelloResponse, Notifications,
    VersionMismatch, DAEMON_RESTART_TIMEOUT_SECS,
};

/// How long a client waits, once the daemon began restarting in place, for
/// the restarted daemon to answer: `rho daemon restart`, and a client
/// attaching again after the daemon detached it as restarting.
//
// Tripwire. The restart first answers the requests the daemon already read,
// then waits up to `RESTART_DRAIN_TIMEOUT` (10 s, in `daemon_host::sessions`)
// for the turns under way to save, then on Unix up to `RENEWAL_TIMEOUT` (45 s,
// in `rho_providers::auth`) for a sign-in renewal to save, then re-executes.
// Measured with the debug binary, all of `rho daemon restart` with no sessions,
// 150 runs each: 22 ms median (25 ms max) idle, and 78 ms median (306 ms max)
// with all 12 cores saturated. 65 s covers both waits, seconds of requests
// before them, a cold page cache for the new binary, and its wait for a config
// someone is saving (2.25 s, or twice that for a file that never stops
// changing).
// Other clients read the number from `rho-protocol` or docs/protocol.md.
pub(crate) const DAEMON_RESTART_TIMEOUT: Duration =
    Duration::from_secs(DAEMON_RESTART_TIMEOUT_SECS);

#[derive(Debug, thiserror::Error)]
pub(crate) enum ConnectError {
    /// Nothing is listening on the socket.
    #[error("rho daemon is not running")]
    NotRunning,
    #[error("could not connect to the rho daemon at {socket}: {source}")]
    Io { socket: PathBuf, source: io::Error },
    #[error(transparent)]
    Handshake(#[from] ClientError),
}

impl ConnectError {
    /// The version mismatch that ended the handshake, as this client read
    /// the daemon's refusal.
    pub(crate) fn version_mismatch(&self) -> Option<VersionMismatch> {
        match self {
            Self::Handshake(ClientError::VersionMismatch(mismatch)) => Some(*mismatch),
            _ => None,
        }
    }

    /// As [`is_incompatible_handshake`].
    pub(crate) fn is_incompatible(&self) -> bool {
        matches!(self, Self::Handshake(error) if is_incompatible_handshake(error))
    }

    /// Whether a daemon that was to come back exited instead: nothing listens
    /// any more, or its exit closed the connection that waited for it, at
    /// whichever step that was.
    pub(crate) fn daemon_exited(&self) -> bool {
        match self {
            Self::NotRunning => true,
            Self::Io { source, .. } => source.kind() == io::ErrorKind::ConnectionReset,
            Self::Handshake(error) => matches!(error, ClientError::Closed | ClientError::Frame(_)),
        }
    }

    /// The handshake's failure, if that is what this is.
    pub(crate) fn into_handshake(self) -> Option<ClientError> {
        match self {
            Self::Handshake(error) => Some(error),
            Self::NotRunning | Self::Io { .. } => None,
        }
    }
}

/// Whether a handshake failed as `error` because the daemon is a build this
/// client cannot talk to: its protocol is incompatible, or its hello
/// unreadable.
pub(crate) fn is_incompatible_handshake(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::VersionMismatch(_) | ClientError::UnreadableHello(_)
    )
}

/// What a `rho` process connects to the daemon as, which decides what its
/// connection may do (#1780).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectAs {
    /// A person's frontend, which answers their sessions' approvals and
    /// questions: the terminal UI, `rho attach`, and `rho acp`.
    Frontend,
    /// A person's command that answers no session's requests, such as
    /// `rho daemon status`, `rho login`, and `rho run --detach`.
    Command,
    /// An agent's session control, `rho mcp serve` and the `sessions` tool,
    /// which the daemon refuses an answer or a hold from.
    Agent,
}

impl ConnectAs {
    /// The hello the `rho` CLI sends for this kind of connection.
    pub(crate) fn hello(self) -> ClientHello {
        let client = ClientInfo {
            name: "rho-cli".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        };
        match self {
            Self::Frontend => ClientHello::frontend(client),
            Self::Command => ClientHello::command(client),
            Self::Agent => ClientHello::agent(client),
        }
    }
}

/// A connection to the daemon: requests go through its client, and the
/// sessions it attaches to send their events to its notifications.
pub(crate) struct Connection {
    pub(crate) client: Client,
    pub(crate) notifications: Notifications,
    pub(crate) hello: HelloResponse,
}

/// Connects to the running daemon and completes the handshake. Never starts
/// a daemon. One of this process that was asked to end counts as not
/// running ([`served_here`]).
pub(crate) async fn connect(
    paths: &DaemonPaths,
    hello: ClientHello,
) -> Result<Connection, ConnectError> {
    tokio::select! {
        biased;
        () = served_here::ending(&paths.socket) => Err(ConnectError::NotRunning),
        connected = async {
            handshake(paths, platform::connect(paths).await, hello).await
        } => connected,
    }
}

/// Opens a raw stream to the running daemon without sending `rho/hello`.
///
/// Used by protocol relays (such as `rho daemon serve --http`) so the remote
/// client completes the handshake directly with the daemon. Never starts a
/// daemon.
pub(crate) async fn connect_raw(paths: &DaemonPaths) -> Result<Stream, ConnectError> {
    match platform::connect(paths).await {
        Ok(Some(stream)) => Ok(stream),
        Ok(None) => Err(ConnectError::NotRunning),
        Err(source) => Err(ConnectError::Io {
            socket: paths.socket.clone(),
            source,
        }),
    }
}

/// Connects to a daemon that began restarting in place, once the restarted
/// daemon answers, and completes the handshake. Bound it with
/// [`DAEMON_RESTART_TIMEOUT`]: where a restart closes the endpoint, this
/// waits until one listens again.
pub(crate) async fn connect_restarting(
    paths: &DaemonPaths,
    hello: ClientHello,
) -> Result<Connection, ConnectError> {
    handshake(paths, platform::connect_restarting(paths).await, hello).await
}

async fn handshake(
    paths: &DaemonPaths,
    connected: io::Result<Option<Stream>>,
    hello: ClientHello,
) -> Result<Connection, ConnectError> {
    let stream = match connected {
        Ok(Some(stream)) => stream,
        Ok(None) => return Err(ConnectError::NotRunning),
        Err(source) => {
            return Err(ConnectError::Io {
                socket: paths.socket.clone(),
                source,
            })
        }
    };
    let options = HandshakeOptions::default().with_hooks_setting();
    let (client, notifications, hello) =
        Client::handshake_with_options(stream, hello, options).await?;
    Ok(Connection {
        client,
        notifications,
        hello,
    })
}
