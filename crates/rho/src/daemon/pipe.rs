//! Connections to this daemon from inside its own process: what the daemon
//! serves on the network itself (`crate::app::daemon_listen`) reaches the
//! daemon over an in-memory pipe, where a bridge of its own process
//! connects to the daemon's socket.
//!
//! A pipe carries the same lines the socket would, and [`BoundDaemon::serve`]
//! serves it the same way: it counts as a connection, hears the daemon's
//! goodbye, and closes with the others. Two things differ.
//!
//! - The daemon takes whoever holds a client's pipe for a client on this
//!   machine, as it does on its socket. Only the hello says otherwise, which
//!   the relay between the pipe and a remote client stamps
//!   (`daemon_http::bridge`), so a pipe goes to that relay and to nothing
//!   else. [`Pipes::open`] asks for the [`Opener`] so that none is opened
//!   before its client signed in, but does not enforce it.
//! - No opening line is read from one ([`super::reverse::sort`]). A reverse
//!   channel is asked for by [`Pipes::open_reverse`], so nothing a remote
//!   client sends can turn its pipe into one.
//!
//! [`BoundDaemon::serve`]: super::server::BoundDaemon::serve

use std::{fmt, io};

use rho_protocol::DaemonIdentity;
use tokio::{io::DuplexStream, sync::mpsc};

use super::reverse::ReverseStream;

/// The buffer between a pipe's two ends, each way.
//
// Backpressure, not buffering, as the bridge's binary frames are
// (`daemon_http::bridge::STREAM_FRAME_BYTES`, 64 KiB).
const PIPE_BYTES: usize = 64 * 1024;

/// Who is on the other end of a connection that came over the network,
/// known from the token it signed in with, never from what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Opener {
    /// A paired device, by its token's name: its hellos carry
    /// `bridge_device`.
    Device(String, String),
    /// A linked machine, by its daemon's id and the name this machine calls
    /// it: its hellos carry `bridge_peer`, as an agent's with no
    /// capability, and its sessions get this machine's environment alone.
    Machine(DaemonIdentity),
}

impl fmt::Display for Opener {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Device(name, _) => write!(formatter, "daemon token {name:?}"),
            Self::Machine(peer) => {
                write!(formatter, "linked machine {:?} ({})", peer.name, peer.id)
            }
        }
    }
}

/// Opens pipes to the daemon that serves the [`PipeListener`] made with it.
#[derive(Clone, Debug)]
pub(crate) struct Pipes(mpsc::UnboundedSender<Piped>);

/// The daemon's end of [`Pipes`], for [`super::server::BoundDaemon::serve`].
pub(crate) struct PipeListener(mpsc::UnboundedReceiver<Piped>);

/// A pipe just opened: the daemon's end of it.
pub(super) enum Piped {
    /// A client's, for the daemon to serve.
    Client(DuplexStream),
    /// A reverse channel to `peer`.
    Reverse {
        peer: DaemonIdentity,
        stream: ReverseStream,
    },
}

/// The two ends pipes are opened and served through.
pub(crate) fn pipes() -> (Pipes, PipeListener) {
    // Unbounded, as each pipe follows a sign-in and waits only for the
    // daemon's accept loop, which takes them as they come.
    let (sender, receiver) = mpsc::unbounded_channel();
    (Pipes(sender), PipeListener(receiver))
}

impl Pipes {
    /// A connection to the daemon for the relay that stamps each hello on it
    /// with `opener`, which nothing here does. Fails once the daemon stopped serving.
    pub(crate) fn open(&self, opener: &Opener) -> io::Result<DuplexStream> {
        tracing::debug!(%opener, "opening a pipe to the daemon");
        self.send(Piped::Client)
    }

    /// A connection to the daemon that is a reverse channel to `peer`, on
    /// which the daemon is the client ([`super::reverse`]). `peer` is the
    /// machine whose token opened the connection. Fails once the daemon
    /// stopped serving.
    pub(crate) fn open_reverse(&self, peer: DaemonIdentity) -> io::Result<DuplexStream> {
        self.send(|stream| Piped::Reverse {
            peer,
            stream: Box::new(stream),
        })
    }

    fn send(&self, piped: impl FnOnce(DuplexStream) -> Piped) -> io::Result<DuplexStream> {
        let (ours, daemons) = tokio::io::duplex(PIPE_BYTES);
        self.0.send(piped(daemons)).map_err(|_| {
            io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "the daemon is stopping or restarting",
            )
        })?;
        Ok(ours)
    }
}

impl PipeListener {
    /// The next pipe opened; `None` once nothing can open one. Cancel safe.
    pub(super) async fn next(&mut self) -> Option<Piped> {
        self.0.recv().await
    }
}
