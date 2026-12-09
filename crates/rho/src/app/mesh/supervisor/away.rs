//! Goodbyes: telling the linked machines this one is going away, as it
//! goes to sleep or its daemon stops ([`Links::say_away`]), and hearing one
//! say so ([`Links::note_away`]), which shows it asleep at once.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use rho_protocol::{methods::MeshAway, AwayReason, Client, ClientError, DaemonId, MeshAwayParams};

use super::{answers, unix_now, Conn, Down, Links};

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

/// How long after a linked machine said it is going away this one asks it,
/// over the same connection, whether it is still there: one that answers
/// did not go, and shows online again, as when its goodbye was a stale one
/// that reached this machine only after it woke and connected again.
//
// A machine that goes is gone within this of its goodbye: macOS waits on
// every app's acknowledgement of its sleep notice for 30 s at most
// (`power/iokit.rs`); logind holds sleep off at most its
// InhibitDelayMaxSec, 5 s by default; the Mac test's slept 4.8 s after its
// goodbye; a stopping daemon stops answering once its goodbye is answered.
// Half again the longest, 30 s, so a real goodbye is never undone; a
// stale one keeps the machine shown asleep this long at most.
const AWAY_CHECK: Duration = Duration::from_secs(45);

/// That a linked machine said, over a live connection, it is going away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Away {
    /// Unix seconds when it said so.
    since: u64,
    reason: AwayReason,
    /// When this machine heard it.
    heard: Instant,
}

impl Away {
    /// How the machine shows once it said so.
    pub(super) fn down(&self) -> Down {
        Down::Asleep {
            since: self.since,
            reason: self.reason,
        }
    }
}

impl Links {
    /// Notes that linked machine `machine`, over its live connection, said
    /// it is going away, as `reason` says: it shows asleep from now on,
    /// until a new connection replaces that one, or it still answers on
    /// this one [`AWAY_CHECK`] later.
    pub(crate) fn note_away(&self, machine: &DaemonId, reason: AwayReason) {
        let away = Away {
            since: unix_now(),
            reason,
            heard: Instant::now(),
        };
        let (live_id, client, closed) = {
            let mut peers = self.peers();
            let Some(Conn::Live(live)) = peers.by_id.get_mut(machine).map(|peer| &mut peer.conn)
            else {
                return;
            };
            live.away = Some(away);
            (live.id, Arc::clone(&live.client), live.close.clone())
        };
        let links = self.clone();
        let machine = machine.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = links.check_gone(&machine, live_id, away, &client) => {}
                () = closed.cancelled() => {}
                () = links.0.stop.cancelled() => {}
            }
        });
    }

    /// Asks `machine`, over `client`, connection `live_id`, [`AWAY_CHECK`]
    /// after it said it is going away, whether it is still there: one that
    /// answers did not go, and shows online again, unless it said so again
    /// meanwhile.
    async fn check_gone(&self, machine: &DaemonId, live_id: u64, away: Away, client: &Client) {
        tokio::time::sleep(AWAY_CHECK).await;
        if !answers(client).await {
            return;
        }
        let mut peers = self.peers();
        let Some(peer) = peers.by_id.get_mut(machine) else {
            return;
        };
        if let Conn::Live(live) = &mut peer.conn {
            if live.id == live_id && live.away == Some(away) {
                live.away = None;
                tracing::info!(machine = %peer.identity.name, daemon = %machine, "a linked machine that said it was going away still answers; online again");
            }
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
        let (mut heard, mut refused, mut unanswered) = (Vec::new(), Vec::new(), Vec::new());
        for ((machine, _), answer) in connected.into_iter().zip(answers) {
            match answer {
                Ok(Ok(_)) => heard.push(machine),
                Ok(Err(error @ ClientError::Rpc { .. })) => {
                    tracing::info!(%machine, %error, "a linked machine refused this one's goodbye");
                    refused.push(machine);
                }
                // Its connection failed before an answer came.
                Ok(Err(error)) => {
                    tracing::info!(%machine, %error, "could not hear whether a linked machine took this one's goodbye");
                    unanswered.push(machine);
                }
                Err(_elapsed) => unanswered.push(machine),
            }
        }
        let outcome = if refused.is_empty() && unanswered.is_empty() {
            "every linked machine heard this one is going away".to_owned()
        } else {
            format!("not every linked machine heard this one is going away; one unanswered within AWAY_TIMEOUT ({AWAY_TIMEOUT:?}) may have heard it anyway")
        };
        tracing::info!(?heard, ?refused, ?unanswered, elapsed_ms, "{outcome}");
    }
}
