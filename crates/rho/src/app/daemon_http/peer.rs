//! The bridge's side of keeping two linked machines connected, and the
//! dialing daemon's side of the same sockets (`docs/mesh.md`).
//!
//! The daemon that dials a linked machine's bridge (`crate::app::mesh::
//! supervisor`) opens two WebSockets there, both with the token the link
//! gave it:
//!
//! - `GET /ws`, the bridge's own WebSocket: the dialing daemon is a client
//!   of the far daemon, as a linked machine ([`carry_client`]).
//! - `GET /peer`, where the roles flip: the far daemon is a client of the
//!   dialing one. The far bridge hands the WebSocket to its daemon as a
//!   reverse channel (`crate::daemon::reverse`), on which that daemon asks;
//!   the dialing daemon relays what arrives into its own socket, stamped as
//!   that linked machine ([`serve_reverse`]), as its own bridge would.
//!
//! Both sockets go the same way, so the link reaches as far as one
//! connection does, and each daemon sees the other as an ordinary bridged
//! client. Every relay here is the bridge's own ([`relay_frames`]).
//!
//! Before it sends a token, the dialing daemon asks `GET /machine` which
//! daemon the bridge serves ([`check_machine`]), so a stale address never
//! gets the token.

use std::{future::Future, path::PathBuf, time::Duration};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{header, Method, Response, StatusCode};
use rho_protocol::{BridgeUrl, DaemonId, DaemonIdentity};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
};
use tokio_tungstenite::{
    tungstenite::{
        client::IntoClientRequest,
        http::HeaderValue,
        protocol::{frame::coding::CloseCode, CloseFrame},
        Error as WsError,
    },
    MaybeTlsStream, WebSocketStream,
};

use super::{
    bridge::{close_frame, relay_frames, websocket_config, ClientSocket, Flow, Opener, Relayed},
    device_pair::host_name,
    server::{refusal, Body},
};
use crate::app::mesh::identity;

/// Where the bridge says which daemon it serves.
pub(super) const MACHINE_ENDPOINT: &str = "/machine";

/// Where a linked machine opens the WebSocket on which this daemon is its
/// client.
pub(super) const PEER_ENDPOINT: &str = "/peer";

/// The longest a dial waits for each of its steps: the address check, and
/// each WebSocket's connection and handshake.
//
// A tripwire for a bridge that took the connection and hung, as for a
// link's requests (`crate::app::mesh::link`): a relayed NetBird round trip
// is a few hundred milliseconds, and the supervisor dials again after it.
const DIAL_TIMEOUT: Duration = Duration::from_secs(30);

/// The most of `GET /machine`'s answer the dialing daemon reads.
//
// A tripwire for a far side that answers without end: the answer is a
// UUID and a version, under 100 bytes.
const MAX_MACHINE_ANSWER_BYTES: usize = 4 * 1024;

/// What `GET /machine` answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MachineAnswer {
    /// The daemon the bridge serves.
    pub(crate) id: DaemonId,
    /// The bridge's rho, as `rho --version` names it.
    pub(crate) version: String,
}

/// Answers `GET /machine` with the daemon whose state is in `state_dir`.
/// It needs no token: a daemon's id is no secret, and the bridge listens
/// only on loopback or a private network.
pub(super) async fn serve_machine(state_dir: PathBuf, method: &Method) -> Response<Body> {
    if method != Method::GET {
        let mut response = refusal(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        response
            .headers_mut()
            .insert(header::ALLOW, header::HeaderValue::from_static("GET"));
        return response;
    }
    let loaded = tokio::task::spawn_blocking(move || identity::load(&state_dir, host_name)).await;
    match loaded {
        Ok(Ok(Some(this))) => {
            let answer = MachineAnswer {
                id: this.id,
                version: env!("CARGO_PKG_VERSION").to_owned(),
            };
            let body = serde_json::to_vec(&answer).expect("an answer encodes");
            let mut response = Response::new(Full::new(Bytes::from(body)).boxed());
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                header::HeaderValue::from_static("application/json"),
            );
            response
        }
        Ok(Ok(None)) => refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "the daemon has not made its identity on this rho home yet",
        ),
        Ok(Err(error)) => {
            eprintln!("rho daemon serve: could not read the daemon's identity: {error:#}");
            refusal(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not read the daemon's identity",
            )
        }
        Err(error) => {
            eprintln!("rho daemon serve: reading the daemon's identity failed: {error}");
            refusal(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not read the daemon's identity",
            )
        }
    }
}

/// Relays a linked machine's `/peer` WebSocket, upgraded on `socket`, to
/// `daemon`, a fresh connection to this machine's daemon that opened as a
/// reverse channel: the daemon asks, and the linked machine answers.
pub(super) async fn relay_peer<S, D>(
    socket: S,
    daemon: D,
    host_env: &Map<String, Value>,
    opener: &Opener,
    draining: impl Future<Output = ()>,
    cut_off: impl Future<Output = CloseFrame>,
) where
    S: AsyncRead + AsyncWrite + Unpin,
    D: AsyncRead + AsyncWrite + Unpin,
{
    let ws = WebSocketStream::from_raw_socket(
        ClientSocket::new(socket),
        tokio_tungstenite::tungstenite::protocol::Role::Server,
        Some(websocket_config()),
    )
    .await;
    let relayed = Relayed {
        host_env,
        opener,
        flow: Flow::Answers,
    };
    relay_frames(ws, daemon, &relayed, draining, cut_off).await;
}

/// Which WebSocket of a linked machine's bridge to dial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Endpoint {
    /// `/ws`: this daemon is the far daemon's client.
    Client,
    /// `/peer`: the far daemon is this daemon's client.
    Reverse,
}

impl Endpoint {
    fn path(self) -> &'static str {
        match self {
            Self::Client => super::server::ENDPOINT,
            Self::Reverse => PEER_ENDPOINT,
        }
    }
}

/// A WebSocket this daemon opened on a linked machine's bridge.
pub(crate) struct Dialed(WebSocketStream<MaybeTlsStream<ClientSocket<TcpStream>>>);

/// Why a dial reached no link.
#[derive(Debug)]
pub(crate) enum DialFailed {
    /// The bridge could not be reached, or answered wrongly: why.
    Unreachable(String),
    /// The bridge refused the link's token, as once its machine unlinked
    /// this one.
    Refused,
    /// The far rho cannot keep a link: it has no such endpoint. `version`
    /// is its rho's, when it said.
    Outdated { version: Option<String> },
}

/// Asks the bridge at `url` which daemon it serves, sending nothing of the
/// link's: its rho's version when it is `expected`.
pub(crate) async fn check_machine(
    url: &BridgeUrl,
    expected: &DaemonId,
) -> Result<String, DialFailed> {
    let unreachable = DialFailed::Unreachable;
    let client = crate::reqwest_client_builder()
        // A bridge listens on a private or overlay address, which a proxy
        // for the internet cannot reach.
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(DIAL_TIMEOUT)
        .build()
        .map_err(|error| unreachable(format!("could not make an HTTP client: {error}")))?;
    let mut response = client
        .get(url.beside(MACHINE_ENDPOINT))
        .send()
        .await
        .map_err(|error| unreachable(format!("could not reach its bridge at {url}: {error}")))?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Err(DialFailed::Outdated { version: None }),
        status => {
            return Err(unreachable(format!(
                "its bridge at {url} answered {status} to {MACHINE_ENDPOINT}"
            )))
        }
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| unreachable(format!("its bridge's answer broke off: {error}")))?
    {
        if body.len() + chunk.len() > MAX_MACHINE_ANSWER_BYTES {
            return Err(unreachable(format!(
                "its bridge's answer ran past MAX_MACHINE_ANSWER_BYTES ({MAX_MACHINE_ANSWER_BYTES})"
            )));
        }
        body.extend_from_slice(&chunk);
    }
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

/// Opens `endpoint` of the bridge at `url` with the link's `token`.
pub(crate) async fn dial(
    url: &BridgeUrl,
    endpoint: Endpoint,
    token: &str,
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
    let parsed = url::Url::parse(&address).expect("a bridge URL is a URL");
    let host = parsed.host_str().unwrap_or_default().to_owned();
    let port = parsed.port_or_known_default().unwrap_or(80);
    let open = async {
        let tcp = TcpStream::connect(format!("{host}:{port}"))
            .await
            .map_err(|error| unreachable(format!("could not reach {address}: {error}")))?;
        // Each message is its own small frame; Nagle would hold each one
        // for a round trip.
        let _ = tcp.set_nodelay(true);
        rho_providers::ensure_rustls_ring_provider();
        tokio_tungstenite::client_async_tls_with_config(
            request,
            ClientSocket::new(tcp),
            Some(websocket_config()),
            None,
        )
        .await
        .map_err(|error| match error {
            WsError::Http(response) => match response.status() {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => DialFailed::Refused,
                StatusCode::NOT_FOUND => DialFailed::Outdated { version: None },
                status => unreachable(format!("{address} answered {status}")),
            },
            error => unreachable(format!("could not open {address}: {error}")),
        })
    };
    let (ws, _) = tokio::time::timeout(DIAL_TIMEOUT, open)
        .await
        .map_err(|_| {
            unreachable(format!(
                "{address} did not open within DIAL_TIMEOUT ({DIAL_TIMEOUT:?})"
            ))
        })??;
    Ok(Dialed(ws))
}

/// `url`, the bridge's WebSocket, with `path` in place of its last segment.
fn websocket_beside(url: &BridgeUrl, path: &str) -> String {
    let beside = url.beside(path);
    match beside.strip_prefix("https://") {
        Some(rest) => format!("wss://{rest}"),
        None => format!("ws://{}", beside.strip_prefix("http://").unwrap_or(&beside)),
    }
}

/// Carries the `/ws` WebSocket this daemon dialed to `peer` to `local`, the
/// end of a stream a [`rho_protocol::Client`] reads and writes on its
/// other end, until either closes or `closing` resolves.
pub(crate) async fn carry_client<L>(
    ws: Dialed,
    local: L,
    peer: &DaemonIdentity,
    closing: impl Future<Output = ()>,
) where
    L: AsyncRead + AsyncWrite + Unpin,
{
    let opener = Opener::Machine(peer.clone());
    let relayed = Relayed {
        host_env: &Map::new(),
        opener: &opener,
        flow: Flow::Answers,
    };
    relay_frames(ws.0, local, &relayed, closing, never_cut_off()).await;
}

/// Serves `peer`'s requests on the `/peer` WebSocket this daemon dialed, by
/// relaying them to `daemon`, a connection to this daemon's own socket,
/// stamped as `peer` with this daemon's `host_env`, as the bridge relays a
/// linked machine's `/ws`, until either closes or `closing` resolves.
pub(crate) async fn serve_reverse<D>(
    ws: Dialed,
    daemon: D,
    peer: &DaemonIdentity,
    host_env: &Map<String, Value>,
    closing: impl Future<Output = ()>,
) where
    D: AsyncRead + AsyncWrite + Unpin,
{
    let opener = Opener::Machine(peer.clone());
    let relayed = Relayed {
        host_env,
        opener: &opener,
        flow: Flow::Asks,
    };
    relay_frames(ws.0, daemon, &relayed, closing, never_cut_off()).await;
}

/// A link is cut off by its supervisor, which ends the relay through
/// `closing`; the far bridge cuts off its own side once unlinked.
async fn never_cut_off() -> CloseFrame {
    std::future::pending::<()>().await;
    close_frame(CloseCode::Policy, String::new())
}

#[cfg(test)]
#[path = "peer_tests.rs"]
mod tests;
