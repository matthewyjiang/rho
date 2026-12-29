//! Reverse channels: a connection to the daemon's socket on which the daemon
//! is the client, not the server. The bridge opens one to hand the daemon a
//! linked machine's `/peer` WebSocket, over which the daemon calls that
//! machine's daemon (`docs/mesh.md`).
//!
//! It opens with one line: [`PREAMBLE`], the daemon's [`ReverseKey`], then
//! the linked machine's identity as JSON. No protocol client sends anything
//! that starts so, as every JSON-RPC message is an object, so the accept
//! loop tells the two apart by the first byte it reads ([`sort`]) and serves
//! every other connection as before.
//!
//! The key is what makes the line the bridge's word: a relay carries a
//! remote client's frames into the socket as lines, so a linked machine
//! could send a first frame that reads as an opening line and pose as any
//! other machine. The daemon mints a new key each time it binds and keeps
//! it in a file of its private state directory, which only the person's own
//! processes read, as only they reach the socket.

use std::{io, path::Path, sync::Arc};

use rho_protocol::DaemonIdentity;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, BufReader};

/// What a reverse channel opens with, before the key.
pub(crate) const PREAMBLE: &str = "rho-reverse-channel ";

/// The longest opening line read, `\n` included.
//
// A tripwire for a client that sends something that only starts like a
// reverse channel: a key is 64 hex digits, and an identity a UUID and a
// machine name of at most 64 characters (`MachineName`), under 300 bytes as
// JSON.
const MAX_OPENING_BYTES: u64 = 4 * 1024;

/// The secret a reverse channel's opening line carries, which the daemon
/// mints when it binds ([`Self::mint`]) and the bridge reads from the
/// daemon's state directory ([`Self::read`]).
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ReverseKey(String);

impl std::fmt::Debug for ReverseKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ReverseKey(..)")
    }
}

impl ReverseKey {
    /// A new key, written to `path`, in the daemon's private state
    /// directory, replacing the last daemon's whole, so a bridge never reads
    /// half of one. Blocking.
    pub(crate) fn mint(path: &Path) -> io::Result<Self> {
        use std::io::Write;

        // 256 bits from the OS's generator, as the bridge's tokens are.
        let key = Self(rho_other_agents::secrets::random_hex::<32>());
        let dir = path.parent().unwrap_or(Path::new("."));
        let mut staged = tempfile::NamedTempFile::new_in(dir)?;
        staged.write_all(key.0.as_bytes())?;
        staged.as_file().sync_all()?;
        staged.persist(path).map_err(|failed| failed.error)?;
        Ok(key)
    }

    /// The key the running daemon minted, from `path`. Blocking.
    pub(crate) fn read(path: &Path) -> io::Result<Self> {
        Ok(Self(std::fs::read_to_string(path)?.trim().to_owned()))
    }

    #[cfg(test)]
    pub(crate) fn of(key: &str) -> Self {
        Self(key.to_owned())
    }
}

/// A connection the daemon serves, read through the buffer [`sort`] peeked
/// with.
pub(crate) type Sorted<S> = BufReader<S>;

/// A stream both read and written, whichever it is.
pub(crate) trait Duplex: AsyncRead + AsyncWrite + Send + Unpin {}

impl<S: AsyncRead + AsyncWrite + Send + Unpin> Duplex for S {}

/// A reverse channel the daemon accepted: from its socket, once its opening
/// line carried the daemon's key ([`sort`]), or from what it serves on the
/// network itself ([`super::pipe::Pipes::open_reverse`]).
pub(crate) type ReverseStream = Box<dyn Duplex>;

/// Where the accept loop hands each reverse channel: the linked machine it
/// is to, whose token opened it, and the connection, with nothing of what
/// that machine sent read.
pub(crate) type ReverseChannels = Arc<dyn Fn(DaemonIdentity, ReverseStream) + Send + Sync>;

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

/// The opening line of a reverse channel to `peer`, for the daemon whose
/// key is `key`.
pub(crate) fn opening(key: &ReverseKey, peer: &DaemonIdentity) -> Vec<u8> {
    let mut line = PREAMBLE.as_bytes().to_vec();
    line.extend_from_slice(key.0.as_bytes());
    line.push(b' ');
    serde_json::to_writer(&mut line, peer).expect("an identity encodes");
    line.push(b'\n');
    line
}

/// Tells a reverse channel from a protocol client's connection by the first
/// byte `stream` sends, reading nothing more of a client's. A reverse
/// channel whose opening line does not read, or does not carry `key`, is an
/// error.
pub(crate) async fn sort<S: AsyncRead + Unpin>(
    stream: S,
    key: &ReverseKey,
) -> io::Result<Opened<S>> {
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
    let (presented, identity) = line
        .strip_prefix(PREAMBLE.as_bytes())
        .and_then(|rest| rest.strip_suffix(b"\n"))
        .and_then(|rest| {
            let mut halves = rest.splitn(2, |&byte| byte == b' ');
            Some((halves.next()?, halves.next()?))
        })
        .ok_or_else(|| {
            invalid(&format!(
                "not a reverse channel's opening line within MAX_OPENING_BYTES ({MAX_OPENING_BYTES})"
            ))
        })?;
    if !rho_other_agents::secrets::constant_time_eq(presented, key.0.as_bytes()) {
        // Denied, not invalid, so the daemon logs it where it is seen: a
        // bridge that read an older daemon's key, or a forged line.
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "a reverse channel without this daemon's key",
        ));
    }
    let peer = serde_json::from_slice(identity)
        .map_err(|error| invalid(&format!("a reverse channel to no machine: {error}")))?;
    Ok(Opened::Reverse { peer, stream })
}

#[cfg(test)]
#[path = "reverse_tests.rs"]
mod tests;
