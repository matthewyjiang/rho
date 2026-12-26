//! The bridge's side of keeping two linked machines connected, and its
//! relay as the dialing daemon carries the same sockets (`docs/mesh.md`).
//!
//! The daemon that dials a linked machine's bridge (`crate::app::mesh::dial`)
//! first asks `GET /machine` which daemon it serves ([`serve_machine`]),
//! then opens two WebSockets there ([`open`]), both with the token the link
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

use std::{future::Future, path::PathBuf};

use hyper::{header, Method, Response, StatusCode};
use rho_protocol::{DaemonId, DaemonIdentity};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
};
use tokio_tungstenite::{
    tungstenite::{handshake::client::Request, protocol::CloseFrame, Error as WsError},
    MaybeTlsStream, WebSocketStream,
};

use super::{
    bridge::{relay_frames, websocket_config, ClientSocket, Flow, Relayed},
    device_pair::host_name,
    redeem::json_answer,
    server::refusal,
};
use crate::{
    app::{
        http_connection::Body,
        mesh::{
            dial_budget::{DialBudget, DialStop, Stalled},
            identity,
        },
        server_log::ServerLog,
    },
    daemon::Opener,
};

/// The bridge's own WebSocket, where a linked machine is this daemon's
/// client.
pub(crate) const CLIENT_ENDPOINT: &str = super::server::ENDPOINT;

/// Where the bridge says which daemon it serves.
pub(crate) const MACHINE_ENDPOINT: &str = "/machine";

/// Where a linked machine opens the WebSocket on which this daemon is its
/// client.
pub(crate) const PEER_ENDPOINT: &str = "/peer";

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
/// only on loopback or a private network. It proves nothing: it keeps a
/// link's token from an address another machine took since, not from one
/// that lies.
pub(super) async fn serve_machine(
    log: ServerLog,
    state_dir: PathBuf,
    method: &Method,
) -> Response<Body> {
    if method != Method::GET {
        let mut response = refusal(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        response
            .headers_mut()
            .insert(header::ALLOW, header::HeaderValue::from_static("GET"));
        return response;
    }
    let loaded = tokio::task::spawn_blocking(move || identity::load(&state_dir, host_name)).await;
    match loaded {
        Ok(Ok(Some(this))) => json_answer(&MachineAnswer {
            id: this.id,
            version: env!("CARGO_PKG_VERSION").to_owned(),
        }),
        Ok(Ok(None)) => refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "the daemon has not made its identity on this rho home yet",
        ),
        Ok(Err(error)) => {
            log.warn(format_args!(
                "could not read the daemon's identity: {error:#}"
            ));
            refusal(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not read the daemon's identity",
            )
        }
        Err(error) => {
            log.warn(format_args!(
                "reading the daemon's identity failed: {error}"
            ));
            refusal(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not read the daemon's identity",
            )
        }
    }
}

/// A WebSocket this daemon opened on a linked machine's bridge
/// (`crate::app::mesh::dial`).
pub(crate) struct Dialed(WebSocketStream<MaybeTlsStream<ClientSocket<TcpStream>>>);

/// Why [`open`] opened no WebSocket.
#[derive(Debug)]
pub(crate) enum OpenFailed {
    /// Connecting or the handshake ran out of its part of the budget.
    Stalled(Stalled),
    /// Connecting or the handshake failed, as this says.
    Ws(WsError),
}

/// Opens the WebSocket `request` asks for, configured as the bridge's own,
/// connecting and then handshaking each within its part of `budget`.
pub(crate) async fn open(request: Request, budget: DialBudget) -> Result<Dialed, OpenFailed> {
    let uri = request.uri();
    let host = uri
        .host()
        .unwrap_or_default()
        .trim_start_matches('[')
        .trim_end_matches(']');
    let port = uri
        .port_u16()
        .unwrap_or(if uri.scheme_str() == Some("wss") {
            443
        } else {
            80
        });
    let tcp = budget
        .bound(DialStop::Connect, TcpStream::connect((host, port)))
        .await
        .map_err(OpenFailed::Stalled)?
        .map_err(|error| OpenFailed::Ws(WsError::Io(error)))?;
    // Each message is its own small frame; Nagle would hold each one for a
    // round trip.
    let _ = tcp.set_nodelay(true);
    rho_providers::ensure_rustls_ring_provider();
    let handshake = tokio_tungstenite::client_async_tls_with_config(
        request,
        ClientSocket::new(tcp),
        Some(websocket_config()),
        None,
    );
    let (ws, _) = budget
        .bound(DialStop::Handshake, handshake)
        .await
        .map_err(OpenFailed::Stalled)?
        .map_err(OpenFailed::Ws)?;
    Ok(Dialed(ws))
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
        log: ServerLog::Daemon,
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
        log: ServerLog::Daemon,
        host_env,
        opener: &opener,
        flow: Flow::Asks,
    };
    relay_frames(ws.0, daemon, &relayed, closing, never_cut_off()).await;
}

/// A link is cut off by its supervisor, which ends the relay through
/// `closing`; the far bridge cuts off its own side once unlinked.
fn never_cut_off() -> impl Future<Output = CloseFrame> {
    std::future::pending()
}
