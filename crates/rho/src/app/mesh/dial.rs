//! Dialing a linked machine's bridge to keep the link up (`supervisor.rs`):
//! first asking which daemon it serves, sending nothing of the link's, then
//! opening its WebSockets with the link's token.
//!
//! The daemon that dials opens two there:
//!
//! - `GET /ws`, the bridge's own WebSocket ([`Endpoint::Client`]): this
//!   daemon is a client of the far daemon, as a linked machine.
//! - `GET /peer` ([`Endpoint::Reverse`]), where the roles flip: the far
//!   bridge hands the WebSocket to its daemon as a reverse channel, on which
//!   that daemon asks this one.
//!
//! Carrying each once open is the bridge's relay
//! (`crate::app::daemon_http::peer`).

use std::{fmt, time::Duration};

use reqwest::StatusCode;
use rho_protocol::{BridgeUrl, DaemonId};
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest, http::HeaderValue, Error as WsError,
};

use super::link::{far_bridge_client, read_capped};
use crate::app::daemon_http::peer::{
    self, Dialed, MachineAnswer, CLIENT_ENDPOINT, MACHINE_ENDPOINT, PEER_ENDPOINT,
};

/// The longest a dial waits for each of its steps: the address check, and
/// each WebSocket's connection and handshake.
//
// A tripwire for a bridge that took the connection and hung, as for a
// link's requests (`super::link`): a relayed NetBird round trip is a few
// hundred milliseconds, and the supervisor dials again after it.
const DIAL_TIMEOUT: Duration = Duration::from_secs(30);

/// The most of `GET /machine`'s answer read.
//
// A tripwire for a far side that answers without end: the answer is a
// UUID and a version, under 100 bytes.
const MAX_MACHINE_ANSWER_BYTES: usize = 4 * 1024;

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
            Self::Client => CLIENT_ENDPOINT,
            Self::Reverse => PEER_ENDPOINT,
        }
    }
}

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

impl fmt::Display for DialFailed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable(why) => formatter.write_str(why),
            Self::Refused => formatter.write_str("its bridge refused this machine's token"),
            Self::Outdated { version } => write!(
                formatter,
                "its rho ({}) can't keep a link",
                version
                    .as_deref()
                    .unwrap_or("from before rho kept links up")
            ),
        }
    }
}

/// Asks the bridge at `url` which daemon it serves, sending nothing of the
/// link's: its rho's version when it is `expected`.
pub(crate) async fn check_machine(
    url: &BridgeUrl,
    expected: &DaemonId,
) -> Result<String, DialFailed> {
    let unreachable = DialFailed::Unreachable;
    let client = far_bridge_client(DIAL_TIMEOUT)
        .map_err(|error| unreachable(format!("could not make an HTTP client: {error:#}")))?;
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
    let body = read_capped(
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
    tokio::time::timeout(DIAL_TIMEOUT, peer::open(request))
        .await
        .map_err(|_| {
            unreachable(format!(
                "{address} did not open within DIAL_TIMEOUT ({DIAL_TIMEOUT:?})"
            ))
        })?
        .map_err(|error| match error {
            WsError::Http(response) => match response.status() {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => DialFailed::Refused,
                StatusCode::NOT_FOUND => DialFailed::Outdated { version: None },
                status => unreachable(format!("{address} answered {status}")),
            },
            error => unreachable(format!("could not open {address}: {error}")),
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
