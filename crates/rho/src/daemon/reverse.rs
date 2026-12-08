//! Reverse channels: a connection to the daemon's socket on which the daemon
//! is the client, not the server. The bridge opens one to hand the daemon a
//! linked machine's `/peer` WebSocket, over which the daemon calls that
//! machine's daemon (`docs/mesh.md`).
//!
//! It opens with one line: [`PREAMBLE`], then the linked machine's identity
//! as JSON. No protocol client sends anything that starts so, as every
//! JSON-RPC message is an object, so the accept loop tells the two apart by
//! the first byte it reads ([`sort`]) and serves every other connection as
//! before. Anything that reaches the socket may open one; that is the
//! person's own account, as with any client of the socket.

use std::{io, sync::Arc};

use rho_protocol::DaemonIdentity;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

use super::RawStream;

/// What a reverse channel opens with, before the identity.
pub(crate) const PREAMBLE: &str = "rho-reverse-channel ";

/// The longest opening line read, `\n` included.
//
// A tripwire for a client that sends something that only starts like a
// reverse channel: an identity is a UUID and a machine name of at most 64
// characters (`MachineName`), under 300 bytes as JSON.
const MAX_OPENING_BYTES: u64 = 4 * 1024;

/// A connection the daemon serves, read through the buffer [`sort`] peeked
/// with.
pub(crate) type Sorted<S> = BufReader<S>;

/// Where the accept loop hands each reverse channel: the linked machine it
/// is to, as the bridge that opened it named it, and the connection, its
/// opening line read.
pub(crate) type ReverseChannels = Arc<dyn Fn(DaemonIdentity, Sorted<RawStream>) + Send + Sync>;

/// What a connection turned out to be.
pub(crate) enum Opened<S> {
    /// A protocol client's, for the daemon to serve; nothing of it is read.
    Client(Sorted<S>),
    /// A reverse channel to `peer`, its opening line read.
    Reverse {
        peer: DaemonIdentity,
        stream: Sorted<S>,
    },
}

/// The opening line of a reverse channel to `peer`.
pub(crate) fn opening(peer: &DaemonIdentity) -> Vec<u8> {
    let mut line = PREAMBLE.as_bytes().to_vec();
    serde_json::to_writer(&mut line, peer).expect("an identity encodes");
    line.push(b'\n');
    line
}

/// Tells a reverse channel from a protocol client's connection by the first
/// byte `stream` sends, reading nothing more of a client's. A reverse
/// channel whose opening line does not read is an error.
pub(crate) async fn sort<S: AsyncRead + Unpin>(stream: S) -> io::Result<Opened<S>> {
    let mut stream = BufReader::new(stream);
    let first = stream.fill_buf().await?.first().copied();
    if first != PREAMBLE.as_bytes().first().copied() {
        return Ok(Opened::Client(stream));
    }
    let mut line = Vec::new();
    (&mut stream)
        .take(MAX_OPENING_BYTES)
        .read_until(b'\n', &mut line)
        .await?;
    let invalid = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_owned());
    let identity = line
        .strip_prefix(PREAMBLE.as_bytes())
        .and_then(|rest| rest.strip_suffix(b"\n"))
        .ok_or_else(|| {
            invalid(&format!(
                "not a reverse channel's opening line within MAX_OPENING_BYTES ({MAX_OPENING_BYTES})"
            ))
        })?;
    let peer = serde_json::from_slice(identity)
        .map_err(|error| invalid(&format!("a reverse channel to no machine: {error}")))?;
    Ok(Opened::Reverse { peer, stream })
}

#[cfg(test)]
#[path = "reverse_tests.rs"]
mod tests;
