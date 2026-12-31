//! How each live link's connection crosses the network, direct or relayed,
//! as the overlay between the two machines says. Best effort: it never
//! touches the connection, and an overlay that says nothing leaves no path.

use std::time::Duration;

use rho_protocol::DaemonId;

use super::{Conn, Links};
use crate::app::overlay::Statuses;

/// How often the live connections' paths are read from the overlays, once
/// for all of them, and at once when one comes up.
//
// An overlay moves a connection between relayed and direct as its hole
// punching succeeds or the network changes, within a minute or so; reading
// it takes `netbird status --json` 0.03 s (`app::overlay::OVERLAY_TIMEOUT`).
const PATH_REFRESH: Duration = Duration::from_secs(60);

impl Links {
    /// Reads how each live connection crosses the network, from the hosts
    /// of their bridges, every [`PATH_REFRESH`] and as one comes up, until
    /// [`Self::stop`]. Apart from the pings, so a wedged overlay CLI never
    /// delays them.
    pub(super) async fn keep_paths(&self) {
        loop {
            let wanted = self.0.read_paths.notified();
            tokio::pin!(wanted);
            wanted.as_mut().enable();
            let bridges: Vec<(DaemonId, String)> = self
                .peers()
                .by_id
                .iter()
                .filter(|(_, peer)| matches!(peer.conn, Conn::Live(_)))
                .filter_map(|(id, peer)| Some((id.clone(), peer.dial.as_ref()?.0.clone())))
                .collect();
            if !bridges.is_empty() {
                let statuses = Statuses::read().await;
                let mut peers = self.peers();
                for (id, url) in bridges {
                    // Unless its bridge changed while the overlays were read.
                    if let Some(peer) = peers
                        .by_id
                        .get_mut(&id)
                        .filter(|peer| peer.dial.as_ref().is_some_and(|(dial, _)| *dial == url))
                    {
                        peer.path = bridge_host(&url).and_then(|host| statuses.path_to(&host));
                    }
                }
            }
            tokio::select! {
                () = self.0.stop.cancelled() => return,
                () = tokio::time::sleep(PATH_REFRESH) => {}
                () = wanted => {}
            }
        }
    }
}

/// The host of the bridge at `url`, as an overlay names it.
fn bridge_host(url: &str) -> Option<String> {
    Some(url::Url::parse(url).ok()?.host_str()?.to_owned())
}
