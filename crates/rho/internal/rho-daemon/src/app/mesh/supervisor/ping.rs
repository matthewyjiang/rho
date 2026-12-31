//! Pinging a linked machine over the live connection ([`Links::ping`]),
//! which times the round trip and finds a connection that died silently.

use std::time::{Duration, Instant};

use rho_protocol::{methods::MeshPing, Client, ClientError, DaemonId, MeshPingParams};

use super::{unix_now, Conn, Links};

/// How often a live connection is pinged.
//
// The bridge's keepalive interval (`daemon_http::bridge::PING_INTERVAL`),
// half the idle timeout common proxies default to.
pub(super) const PING_INTERVAL: Duration = Duration::from_secs(30);

/// The longest a ping waits for its answer before its connection is taken
/// for dead and dialed again.
//
// On a live but lossy link, silence is TCP's retransmission backoff: the
// bridge measured 34.0 s of it at most over 4 flows at 3.1 % loss and a
// 760 ms round trip (`daemon_http::bridge::IDLE_TIMEOUT`). 60 s rides that
// out, and a machine that went to sleep shows unreachable within
// PING_INTERVAL + PING_TIMEOUT, 90 s, of its last answer.
const PING_TIMEOUT: Duration = Duration::from_secs(60);

impl Links {
    /// Pings `client`, connection `live_id` to `id`, every
    /// [`PING_INTERVAL`], first at once, keeping the round trip; returns
    /// once one goes unanswered ([`answers`]).
    pub(super) async fn ping(&self, id: &DaemonId, live_id: u64, client: &Client) {
        loop {
            let sent = Instant::now();
            if !answers(client).await {
                return;
            }
            let rtt_ms = u64::try_from(sent.elapsed().as_millis()).unwrap_or(u64::MAX);
            if let Some(peer) = self.peers().by_id.get_mut(id) {
                peer.last_seen = Some(unix_now());
                if let Conn::Live(live) = &mut peer.conn {
                    if live.id == live_id {
                        live.rtt_ms = Some(rtt_ms);
                    }
                }
            }
            tokio::time::sleep(PING_INTERVAL).await;
        }
    }
}

/// Whether the daemon on `client` answers a ping within [`PING_TIMEOUT`].
/// Any answer counts, as a daemon that doesn't know the ping still answers
/// it.
pub(super) async fn answers(client: &Client) -> bool {
    let answered = tokio::time::timeout(
        PING_TIMEOUT,
        client.request::<MeshPing>(&MeshPingParams::default()),
    )
    .await;
    matches!(answered, Ok(Ok(_) | Err(ClientError::Rpc { .. })))
}
