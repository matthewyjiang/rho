//! Opening a connection to a linked machine, for the link kept up
//! (`supervisor.rs`): by dialing its bridge ([`connect`]), or by taking the
//! reverse channel this machine's bridge opened once it dialed this one
//! ([`accept`]). Either way, it is a [`Client`] of the other's daemon,
//! once that daemon answered as the linked machine.
//!
//! Dialing first asks which daemon the bridge serves, sending nothing of
//! the link's, then opens two WebSockets with the link's token:
//!
//! - `GET /ws`, the bridge's own WebSocket ([`Endpoint::Client`]): this
//!   daemon is a client of the far daemon, as a linked machine.
//! - `GET /peer` ([`Endpoint::Reverse`]), where the roles flip: the far
//!   bridge hands the WebSocket to its daemon as a reverse channel, on which
//!   that daemon asks this one.
//!
//! Each step waits at most its part of a [`DialBudget`], so a bridge that
//! took the connection and went silent fails the dial as
//! [`DialFailed::Stalled`], and the supervisor dials again after it.
//! Carrying each once open is the bridge's relay
//! (`crate::app::daemon_http::peer`).

use std::{fmt, time::Instant};

use reqwest::StatusCode;
use rho_protocol::{
    BridgeUrl, Client, ClientError, ClientHello, ClientInfo, DaemonId, DaemonIdentity,
    HandshakeOptions, LinkOpener, Notifications,
};
use rho_sdk::CancellationToken;
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    task::JoinSet,
};
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest, http::HeaderValue, Error as WsError,
};

use super::{
    dial_budget::{Answer, DialBudget, DialStop, FarBridge, Stalled, Unsent},
    store::DialToken,
    supervisor::Halves,
};
use crate::app::daemon_http::peer::{
    self, Dialed, MachineAnswer, OpenFailed, CLIENT_ENDPOINT, MACHINE_ENDPOINT, PEER_ENDPOINT,
};
use rho_daemon_link::daemon::{reverse::ReverseStream, DaemonPaths};

/// The most of `GET /machine`'s answer read.
//
// A tripwire for a far side that answers without end: the answer is a
// UUID and a version, under 100 bytes.
const MAX_MACHINE_ANSWER_BYTES: usize = 4 * 1024;

/// The buffer between a link's `/ws` relay and the client that reads it.
//
// Backpressure, not buffering, as the bridge's binary frames are
// (`daemon_http::bridge::STREAM_FRAME_BYTES`, 64 KiB).
const DUPLEX_BYTES: usize = 64 * 1024;

/// Which WebSocket of a linked machine's bridge to dial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Endpoint {
    /// `/ws`: this daemon is the far daemon's client.
    Client,
    /// `/peer`: the far daemon is this daemon's client.
    Reverse,
}

impl Endpoint {
    fn path(self) -> &'static str {
        match self {
            Self::Client => CLIENT_ENDPOINT,
            Self::Reverse => PEER_ENDPOINT,
        }
    }
}

/// Why a dial reached no link.
#[derive(Debug)]
pub(super) enum DialFailed {
    /// The bridge could not be reached, or answered wrongly: why.
    Unreachable(String),
    /// A step of reaching the bridge `at` waited out its part of the
    /// budget, as `stalled` says.
    Stalled { at: String, stalled: Stalled },
    /// The bridge refused the link's token, as once its machine unlinked
    /// this one.
    Refused,
    /// The far rho cannot keep a link: it has no such endpoint. `version`
    /// is its rho's, when it said.
    Outdated { version: Option<String> },
}

impl fmt::Display for DialFailed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable(why) => formatter.write_str(why),
            Self::Stalled { at, stalled } => write!(formatter, "{at}: {stalled}"),
            Self::Refused => formatter.write_str("its bridge refused this machine's token"),
            Self::Outdated { version } => write!(
                formatter,
                "its rho ({}) and this one can't keep a link",
                version
                    .as_deref()
                    .unwrap_or("from before rho kept links up")
            ),
        }
    }
}

/// Asks the bridge at `url` which daemon it serves, within `budget`,
/// sending nothing of the link's: its rho's version when it is `expected`.
async fn check_machine(
    url: &BridgeUrl,
    expected: &DaemonId,
    budget: DialBudget,
) -> Result<String, DialFailed> {
    let unreachable = DialFailed::Unreachable;
    let bridge = FarBridge::new(budget)
        .map_err(|error| unreachable(format!("could not make an HTTP client: {error:#}")))?;
    let request = bridge.get(&url.beside(MACHINE_ENDPOINT));
    let mut response =
        bridge
            .send(request, Answer::First)
            .await
            .map_err(|unsent| match unsent {
                Unsent::Stalled(stalled) => DialFailed::Stalled {
                    at: format!("its bridge at {url}"),
                    stalled,
                },
                Unsent::Failed(error) => {
                    unreachable(format!("could not reach its bridge at {url}: {error}"))
                }
            })?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err(DialFailed::Outdated { version: None }),
        status => {
            return Err(unreachable(format!(
                "its bridge at {url} answered {status} to {MACHINE_ENDPOINT}"
            )))
        }
    }
    let body = bridge
        .read_capped(
            &mut response,
            ("MAX_MACHINE_ANSWER_BYTES", MAX_MACHINE_ANSWER_BYTES),
        )
        .await
        .map_err(|why| unreachable(format!("its bridge at {url}: {why}")))?;
    let answer: MachineAnswer = serde_json::from_slice(&body).map_err(|_| {
        unreachable(format!(
            "its bridge at {url} answered something that is not a machine"
        ))
    })?;
    if answer.id != *expected {
        return Err(unreachable(format!(
            "the bridge at {url} serves another machine ({}); nothing was sent to it",
            answer.id
        )));
    }
    Ok(answer.version)
}

/// Opens `endpoint` of the bridge at `url` with the link's `token`, within
/// `budget`.
async fn dial(
    url: &BridgeUrl,
    endpoint: Endpoint,
    token: &str,
    budget: DialBudget,
) -> Result<Dialed, DialFailed> {
    let unreachable = DialFailed::Unreachable;
    let address = websocket_beside(url, endpoint.path());
    let mut request = address
        .as_str()
        .into_client_request()
        .map_err(|error| unreachable(format!("{address} is no WebSocket address: {error}")))?;
    let bearer = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| unreachable("the link's token is no header value".to_owned()))?;
    request.headers_mut().insert("authorization", bearer);
    peer::open(request, budget)
        .await
        .map_err(|error| match error {
            OpenFailed::Stalled(stalled) => DialFailed::Stalled {
                at: address.clone(),
                stalled,
            },
            OpenFailed::Ws(WsError::Http(response)) => match response.status() {
                // What the bridge answers a token it no longer keeps. Its 403
                // refuses only a device's token, which no link sends, so a 403
                // is from something in front of it, as a proxy.
                StatusCode::UNAUTHORIZED => DialFailed::Refused,
                StatusCode::NOT_FOUND => DialFailed::Outdated { version: None },
                status => unreachable(format!("{address} answered {status}")),
            },
            OpenFailed::Ws(error) => unreachable(format!("could not open {address}: {error}")),
        })
}

/// Dials linked machine `peer` at its bridge `url` with the link's
/// `token`, as the daemon `this`: checks the bridge serves `peer`, opens
/// its `/ws`, on which this daemon is the far one's client, and its
/// `/peer`, whose requests it relays into its own socket stamped as `peer`,
/// with `host_env` as their environment. Each step waits at most its part
/// of `budget`.
pub(super) async fn connect(
    url: &BridgeUrl,
    peer: &DaemonIdentity,
    token: &DialToken,
    this: &DaemonId,
    host_env: &Map<String, Value>,
    budget: DialBudget,
) -> Result<Opened, DialFailed> {
    let version = check_machine(url, &peer.id, budget).await?;
    let outdated = |failed: DialFailed| match failed {
        DialFailed::Outdated { version: None } => DialFailed::Outdated {
            version: Some(version.clone()),
        },
        failed => failed,
    };
    let close = CancellationToken::new();
    let mut halves = Halves::default();
    let ws = dial(url, Endpoint::Client, token.secret(), budget)
        .await
        .map_err(outdated)?;
    // The far bridge connects to its daemon before it accepts a WebSocket.
    let reached = Instant::now();
    let (local, remote) = tokio::io::duplex(DUPLEX_BYTES);
    halves.asking.spawn({
        let (peer, close) = (peer.clone(), close.clone());
        async move { peer::carry_client(ws, remote, &peer, close.cancelled()).await }
    });
    let (client, notifications, pid) = handshake(local, &peer.id, &mut halves.asking, budget)
        .await
        .map_err(outdated)?;
    let reverse = dial(url, Endpoint::Reverse, token.secret(), budget)
        .await
        .map_err(outdated)?;
    let paths = DaemonPaths::of_this_process()
        .map_err(|error| DialFailed::Unreachable(format!("{error:#}")))?;
    let daemon = rho_daemon_link::daemon::connect_raw(&paths)
        .await
        .map_err(|error| {
            DialFailed::Unreachable(format!("could not reach this daemon: {error}"))
        })?;
    halves.answering.spawn({
        let (peer, close, host_env) = (peer.clone(), close.clone(), host_env.clone());
        async move {
            peer::serve_reverse(reverse, daemon, &peer, &host_env, close.cancelled()).await;
        }
    });
    Ok(Opened {
        client,
        notifications,
        opened_by: LinkOpener::ThisMachine,
        dialer: this.clone(),
        pid,
        reached,
        halves,
        close,
    })
}

/// Takes `stream`, a reverse channel this machine's bridge opened for
/// linked machine `peer`, whose daemon dialed it, and that reached this one
/// by `reached`, once `peer`'s daemon answers on it as `peer` within `budget`.
pub(super) async fn accept(
    stream: ReverseStream,
    peer: &DaemonIdentity,
    reached: Instant,
    budget: DialBudget,
) -> Result<Opened, DialFailed> {
    let mut halves = Halves::default();
    let (client, notifications, pid) =
        handshake(stream, &peer.id, &mut halves.asking, budget).await?;
    Ok(Opened {
        client,
        notifications,
        opened_by: LinkOpener::Peer,
        dialer: peer.id.clone(),
        pid,
        reached,
        halves,
        close: CancellationToken::new(),
    })
}

/// A connection just opened to a linked machine, with what keeps it.
pub(super) struct Opened {
    pub(super) client: Client,
    pub(super) notifications: Notifications,
    pub(super) opened_by: LinkOpener,
    /// The daemon that dialed: this one or the peer.
    pub(super) dialer: DaemonId,
    /// The process of the peer's daemon that answered on it.
    pub(super) pid: u32,
    /// A time by which it had reached that daemon, which so ran by then:
    /// once the far bridge accepted it, or, as the peer's daemon dialed, once
    /// it came.
    pub(super) reached: Instant,
    /// The tasks it runs on: its I/O and relays.
    pub(super) halves: Halves,
    /// Ends the relays gracefully.
    pub(super) close: CancellationToken,
}

/// Handshakes on `stream` with linked machine `expected`'s daemon, running
/// its I/O in `parts`: the client, its notifications and the daemon's pid
/// once the daemon answered as `expected`, within `budget`'s first answer.
async fn handshake<S>(
    stream: S,
    expected: &DaemonId,
    parts: &mut JoinSet<()>,
    budget: DialBudget,
) -> Result<(Client, Notifications, u32), DialFailed>
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let options = HandshakeOptions::default().with_hooks_setting();
    let (handshake, io) = Client::handshake_with_io_options(stream, hello(), options);
    parts.spawn(io);
    let handshaken = budget.bound(DialStop::Hello, handshake).await;
    let (client, notifications, answered) = match handshaken {
        Ok(Ok(handshaken)) => handshaken,
        Ok(Err(ClientError::VersionMismatch(_) | ClientError::UnreadableHello(_))) => {
            return Err(DialFailed::Outdated { version: None })
        }
        Ok(Err(error)) => {
            return Err(DialFailed::Unreachable(format!(
                "its daemon refused the connection: {error}"
            )))
        }
        Err(stalled) => {
            return Err(DialFailed::Stalled {
                at: "its daemon".to_owned(),
                stalled,
            })
        }
    };
    match client.daemon_identity() {
        Some(identity) if identity.id == *expected => {
            Ok((client, notifications, answered.daemon.pid))
        }
        Some(identity) => Err(DialFailed::Unreachable(format!(
            "its daemon answered as another machine ({})",
            identity.id
        ))),
        None => Err(DialFailed::Outdated {
            version: Some(answered.daemon.version),
        }),
    }
}

/// What every connection a link opens says it is. It offers no codec,
/// which the relays a link runs on rely on: they carry text frames alone
/// (`daemon_http::bridge::Flow::Answers`).
fn hello() -> ClientHello {
    ClientHello::agent(ClientInfo {
        name: "rho-daemon".to_owned(),
        version: env!("RHO_APP_VERSION").to_owned(),
    })
}

/// `url`, the bridge's WebSocket, with `path` in place of its last segment.
fn websocket_beside(url: &BridgeUrl, path: &str) -> String {
    let beside = url.beside(path);
    match beside.strip_prefix("https://") {
        Some(rest) => format!("wss://{rest}"),
        None => format!("ws://{}", beside.strip_prefix("http://").unwrap_or(&beside)),
    }
}

#[cfg(test)]
#[path = "dial_tests.rs"]
mod tests;
