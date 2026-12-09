//! Goodbyes: telling the linked machines this one is going away, as it
//! goes to sleep or its daemon stops ([`Links::say_away`]), and hearing one
//! say so ([`Links::note_away`]), which shows it asleep at once.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use rho_protocol::{methods::MeshAway, AwayReason, Client, DaemonId, MeshAwayParams};

use super::{unix_now, Conn, Down, Links, Live};

/// The longest a goodbye waits for the machines it goes to, all at once.
//
// The machine waits on it to sleep, which logind holds off for at most its
// InhibitDelayMaxSec, 5 s by default; the far daemon answers at once, so it
// takes a relayed round trip, a few hundred milliseconds. An answer may
// never come though the goodbye arrived, as over a network that goes down
// on the same sleep notice (NetBird's macOS client takes its overlay down
// then): on the Mac test of 2026-12-09, the far daemon took a goodbye 90 ms
// after it was sent, and no answer came back.
const AWAY_TIMEOUT: Duration = Duration::from_secs(2);

impl Links {
    /// Notes that linked machine `machine`, over its live connection, said
    /// it is going away, as `reason` says: it shows asleep from now on,
    /// until a new connection replaces that one.
    pub(crate) fn note_away(&self, machine: &DaemonId, reason: AwayReason) {
        let mut peers = self.peers();
        if let Some(Conn::Live(live)) = peers.by_id.get_mut(machine).map(|peer| &mut peer.conn) {
            live.away = Some((unix_now(), reason));
        }
    }

    /// Says goodbye, as `reason` says, to every linked machine connected
    /// now, all at once, waiting at most [`AWAY_TIMEOUT`] in all, and logs
    /// which answered that they heard it. One that did not may have heard
    /// it anyway, as its answer may be lost to a network going down as this
    /// machine sleeps.
    pub(crate) async fn say_away(&self, reason: AwayReason) {
        let connected: Vec<(String, Arc<Client>)> = self
            .peers()
            .by_id
            .values()
            .filter_map(|peer| match &peer.conn {
                Conn::Live(live) => Some((peer.identity.name.clone(), Arc::clone(&live.client))),
                Conn::Down(_) => None,
            })
            .collect();
        if connected.is_empty() {
            return;
        }
        let params = MeshAwayParams::new(reason);
        let started = Instant::now();
        let answers = futures_util::future::join_all(connected.iter().map(|(_, client)| {
            tokio::time::timeout(AWAY_TIMEOUT, client.request::<MeshAway>(&params))
        }))
        .await;
        let elapsed_ms = started.elapsed().as_millis();
        let (mut heard, mut unconfirmed) = (Vec::new(), Vec::new());
        for ((machine, _), answer) in connected.into_iter().zip(answers) {
            match answer {
                Ok(Ok(_)) => heard.push(machine),
                Ok(Err(error)) => {
                    tracing::info!(%machine, %error, "a linked machine did not take this one's goodbye");
                    unconfirmed.push(machine);
                }
                Err(_elapsed) => unconfirmed.push(machine),
            }
        }
        if unconfirmed.is_empty() {
            tracing::info!(
                ?heard,
                ?unconfirmed,
                elapsed_ms,
                "every linked machine heard this one is going away"
            );
        } else {
            tracing::info!(
                ?heard,
                ?unconfirmed,
                elapsed_ms,
                "not every linked machine answered this one's goodbye within AWAY_TIMEOUT ({AWAY_TIMEOUT:?}); one may have heard it though its answer was lost, as to a network going down as this machine sleeps"
            );
        }
    }
}

impl Live {
    /// How the machine shows while this connection lasts, once it said it
    /// is going away: asleep, though the connection may last until it
    /// sleeps or stops.
    pub(super) fn going(&self) -> Option<Down> {
        self.away
            .map(|(since, reason)| Down::Asleep { since, reason })
    }
}
