//! Reverse channels: a connection to the daemon on which the daemon is the
//! client, not the server. Its bridge opens one ([`super::Pipes::open_reverse`])
//! to hand the daemon a linked machine's `/peer` WebSocket, over which the
//! daemon calls that machine's daemon (`docs/mesh.md`).

use std::sync::Arc;

use rho_protocol::DaemonIdentity;
use tokio::io::{AsyncRead, AsyncWrite};

/// A stream both read and written, whichever it is.
pub trait Duplex: AsyncRead + AsyncWrite + Send + Unpin {}

impl<S: AsyncRead + AsyncWrite + Send + Unpin> Duplex for S {}

/// A reverse channel the daemon accepted.
pub type ReverseStream = Box<dyn Duplex>;

/// Where the accept loop hands each reverse channel: the linked machine it
/// is to, whose token opened it, and the connection, with nothing of what
/// that machine sent read.
pub type ReverseChannels = Arc<dyn Fn(DaemonIdentity, ReverseStream) + Send + Sync>;
