//! Checking, from this machine, the bridge setup started, without depending
//! on reaching it where it listens. NetBird's userspace client on macOS
//! routes the machine's own overlay address through its tunnel, where a
//! connection from the machine to itself never completes, though other
//! machines reach the bridge there.
//!
//! So the proof that the bridge serves is local ([`check`]): once it
//! listens, the bridge records in the rho home its pid, where it listens,
//! and the credential store it reads its tokens from, afresh for each
//! connection ([`bridge_store`]). A running bridge on this rho home that
//! recorded the listen address, reading the store a token was written to,
//! accepts that token. Asking it over the network then only rules out a
//! stale record, when the connection is refused or nothing holds the port;
//! any other failure, as a connection that never completes, is a warning
//! ([`Unreached`]).

use std::{net::SocketAddr, path::Path, time::Duration};

use rho_providers::credentials::CredentialStoreBackend;

use super::{bridge_store, peer::MACHINE_ENDPOINT};

/// How long setup waits for the bridge it started to serve.
//
// Tripwire. Measured on Linux under systemd 249, 4 runs with no daemon
// running: the whole setup, the service start, the daemon's start on the
// first upgrade and the probe included, took 1.22 to 2.72 s. Setup waits
// for the daemon no longer: with a stand-in service manager that starts
// the bridge at once, the whole setup took 0.23 s (3 runs, one Linux
// machine).
#[cfg(unix)]
pub(super) const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(unix)]
pub(super) const PROBE_INTERVAL: Duration = Duration::from_millis(200);

/// How long this machine waits for a bridge that recorded it serves to
/// answer it ([`ask`]).
//
// Tripwire. The bridge listens on this machine's own address: measured 5
// connects to it, open and closed ports alike, each answered in under 10 ms,
// and 5 `GET /machine` asked of a bridge each answered in under 5 ms (one
// Linux machine).
pub(super) const REACH_TIMEOUT: Duration = Duration::from_secs(5);

/// A bridge that serves where asked, as its record says and as far as this
/// machine can tell.
#[derive(Debug)]
pub(super) struct Serving {
    /// The bridge's process.
    pub(super) pid: u32,
    /// The credential store it reads its tokens from.
    pub(super) backend: CredentialStoreBackend,
    /// Why this machine could not connect to it, when it could not.
    pub(super) unreached: Option<Unreached>,
}

/// What [`check`] found of the bridge on an address.
#[derive(Debug)]
pub(super) enum Check {
    /// This machine no longer has the address, as when its overlay is down
    /// or gave it another: no bridge can serve there.
    AddressGone,
    /// No bridge serves there.
    NotServing,
    /// A bridge serves there.
    Serving(Serving),
}

/// Whether a bridge on `rho_home` serves on `listen`: this machine has the
/// address, a bridge that runs recorded it ([`bridge_store::Recorded::serving`]), and
/// asking it there ([`ask`]) is not refused. A refusal says nothing listens
/// there, as when the recorded pid is another process's since. Any other
/// failure, as a connection that never completes, leaves the record's
/// word while something holds the port, as binding it here tells.
pub(super) async fn check(rho_home: &Path, listen: SocketAddr) -> anyhow::Result<Check> {
    let address_gone = std::net::TcpListener::bind(SocketAddr::new(listen.ip(), 0))
        .is_err_and(|error| error.kind() == std::io::ErrorKind::AddrNotAvailable);
    if address_gone {
        return Ok(Check::AddressGone);
    }
    let Some((pid, backend)) = bridge_store::running_on(rho_home)?
        .and_then(|bridges| bridges.serving(listen).map(|pid| (pid, bridges.backend)))
    else {
        return Ok(Check::NotServing);
    };
    let why = match tokio::time::timeout(REACH_TIMEOUT, ask(listen)).await {
        Ok(Ok(())) => None,
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
            return Ok(Check::NotServing)
        }
        Ok(Err(error)) => Some(error.to_string()),
        Err(_) => Some(format!(
            "it did not answer within REACH_TIMEOUT ({REACH_TIMEOUT:?})"
        )),
    };
    if why.is_some() && std::net::TcpListener::bind(listen).is_ok() {
        return Ok(Check::NotServing);
    }
    Ok(Check::Serving(Serving {
        pid,
        backend,
        unreached: why.map(|why| Unreached { listen, why }),
    }))
}

/// Asks the bridge on `listen` which daemon it serves (`GET /machine`),
/// which it answers without its daemon, and waits for the first byte of
/// any answer: a program that takes the connection but is no web server
/// does not answer.
async fn ask(listen: SocketAddr) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let mut stream = tokio::net::TcpStream::connect(listen).await?;
    stream
        .write_all(
            format!(
                "GET {MACHINE_ENDPOINT} HTTP/1.1\r\nHost: {listen}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await?;
    match stream.read(&mut [0; 1]).await? {
        0 => Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "it closed the connection without an answer",
        )),
        _ => Ok(()),
    }
}

/// [`check`], until a bridge serves or the address is gone, trying for at
/// most [`PROBE_TIMEOUT`], which a last try's [`REACH_TIMEOUT`] may
/// outlast.
#[cfg(unix)]
pub(super) async fn wait_serving(rho_home: &Path, listen: SocketAddr) -> anyhow::Result<Check> {
    let started = tokio::time::Instant::now();
    loop {
        let found = check(rho_home, listen).await?;
        if !matches!(found, Check::NotServing) || started.elapsed() >= PROBE_TIMEOUT {
            return Ok(found);
        }
        tokio::time::sleep(PROBE_INTERVAL).await;
    }
}

/// This machine could not connect to its bridge, which serves on `listen`:
/// a warning for a person, which says how to check from another machine.
#[derive(Debug)]
pub(super) struct Unreached {
    listen: SocketAddr,
    why: String,
}

impl std::fmt::Display for Unreached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { listen, why } = self;
        write!(
            f,
            "this machine could not reach its bridge on {listen}: {why}. The bridge serves there, so other machines may still reach it: some overlays, such as NetBird on macOS, do not route a machine's own address back to it. Check from another machine on the network with `curl http://{listen}/machine`, or with `rho machines` there once linked"
        )
    }
}
