//! One connection to a linked machine, from when it came up until it ends
//! ([`carry`]), and how it gives way to another without failing what still
//! runs on it.
//!
//! A connection has two halves, one for each daemon that asks: this one
//! asks on its client, and answers what the other asks on the channel it
//! dialed for it ([`Halves`]). A daemon ends only the half it asks on, once
//! it asks on another connection and nothing here uses the old one any more
//! ([`PeerLink`]). Neither needs to know when the other switched:
//!
//! - The dialer keeps the half the other asks on until the other ends it,
//!   so what the other asked is still answered.
//! - The other may end its half before its new connection came up here, as
//!   it had it first, or as a rho from before halves did at once, whatever
//!   ran on it, or because it woke from sleep and dials again. This
//!   daemon's half still works, so the connection stays the link for
//!   [`SWITCH_GRACE`], but gives way to whichever comes up next, and this
//!   daemon dials too ([`Links::given_up`]).
//!
//! What still runs on a connection that is no longer the link finishes on
//! it ([`outlive`]). [`REPLACED_LIMIT`] ends one something never lets go
//! of, and unlinking the machine, or stopping, ends it at once.
//!
//! [`Links::given_up`]: super::Links::given_up

use std::{convert::Infallible, future::Future, sync::Arc, time::Duration};

use rho_protocol::Client;
use rho_sdk::CancellationToken;
use tokio::{sync::mpsc, task::JoinSet};

use crate::app::mesh::routes::SessionRoutes;

/// How long a connection whose other daemon stopped asking on it stays the
/// link while no other replaces it.
//
// The other daemon ends its half once it asks on the new connection, which
// this one has a round trip later, once its own hello is answered: 34 ms at
// most over 4,000 swaps on loopback. A relayed overlay's round trip is a
// few hundred milliseconds. On a network slower than this the link shows
// down until the new connection comes up, and what runs on the old one
// still finishes.
const SWITCH_GRACE: Duration = Duration::from_secs(10);

/// The longest a connection is kept for what still uses it once it is no
/// longer the link.
//
// The longest bounded use is a session's `wait`: 50 s (`MAX_WAIT_SECS`), and
// up to 10 s (`PEER_TIMEOUT`) each for its turn and for its observe. A `new`
// or a prompt has no bound of its own, so this is also where one never
// answered ends: nearly twice the longest bounded use.
const REPLACED_LIMIT: Duration = Duration::from_secs(120);

/// A live connection to a linked machine's daemon, as session control uses
/// it (`Links::link`): its client, and the route of each session it
/// observes there. Holding one keeps the connection open once another
/// replaced it, for at most [`REPLACED_LIMIT`], so hold it for as long as a
/// request or an observation runs on it, and no longer.
#[derive(Clone)]
pub(crate) struct PeerLink {
    pub(crate) client: Arc<Client>,
    pub(crate) routes: Arc<SessionRoutes>,
    /// Closes [`Uses`]'s channel once every clone dropped.
    _used: mpsc::Sender<Infallible>,
}

/// Hears when nothing uses a connection any more.
pub(super) struct Uses(mpsc::Receiver<Infallible>);

impl PeerLink {
    pub(super) fn new(client: Arc<Client>, routes: Arc<SessionRoutes>) -> (Self, Uses) {
        let (used, uses) = mpsc::channel(1);
        let link = Self {
            client,
            routes,
            _used: used,
        };
        (link, Uses(uses))
    }
}

impl Uses {
    /// Resolves once every [`PeerLink`] of the connection dropped.
    async fn over(&mut self) {
        while self.0.recv().await.is_some() {}
    }
}

/// The tasks a connection runs on, by the daemon that asks on them.
#[derive(Default)]
pub(in crate::app::mesh) struct Halves {
    /// This daemon's client: its I/O, relay and notifications. The first to
    /// end ends the half.
    pub(in crate::app::mesh) asking: JoinSet<()>,
    /// The other daemon's requests, relayed to this one. Empty on a
    /// connection the other dialed: its bridge's `/ws` carries them.
    pub(in crate::app::mesh) answering: JoinSet<()>,
}

/// What ends or replaces a connection from outside it.
#[derive(Clone)]
pub(super) struct Signals {
    /// Ends it at once, as one taken for dead.
    pub(super) close: CancellationToken,
    /// Another connection replaced it, and nothing takes it up any more.
    pub(super) replaced: CancellationToken,
    /// Its machine is no longer linked.
    pub(super) forgotten: CancellationToken,
    /// The daemon keeps no links any more.
    pub(super) stop: CancellationToken,
}

impl Signals {
    /// Resolves once the connection must end at once.
    pub(super) async fn ended(&self) {
        tokio::select! {
            () = self.close.cancelled() => {}
            () = self.forgotten.cancelled() => {}
            () = self.stop.cancelled() => {}
        }
    }
}

/// How a connection stopped being the link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stopped {
    /// It ended, with nothing in its place.
    Ended,
    /// The other daemon stopped asking on it, and none replaced it within
    /// [`SWITCH_GRACE`]: no longer the link, though what runs on it goes on.
    GivenUp,
    /// Another replaced it.
    Replaced,
}

/// Carries a connection for as long as it is the link, with `upkeep`, what
/// this daemon runs over it only then. Calls `given_up` once the other
/// daemon stops asking on it, from when it only waits to be replaced. Its
/// halves stay up for [`outlive`], unless it ended.
pub(super) async fn carry(
    halves: &mut Halves,
    mut upkeep: JoinSet<()>,
    signals: &Signals,
    given_up: impl FnOnce(),
) -> Stopped {
    let Halves { asking, answering } = halves;
    let waited = async {
        if answering.is_empty() {
            return std::future::pending().await;
        }
        answering.join_next().await;
        given_up();
        tokio::time::sleep(SWITCH_GRACE).await;
    };
    tokio::select! {
        // A connection that broke as it was replaced was replaced.
        biased;
        () = signals.replaced.cancelled() => Stopped::Replaced,
        () = signals.ended() => Stopped::Ended,
        _ = asking.join_next() => Stopped::Ended,
        // Ends once a ping goes unanswered.
        _ = upkeep.join_next() => Stopped::Ended,
        () = waited => Stopped::GivenUp,
    }
}

/// Keeps a connection to `machine` that is no longer the link until neither
/// daemon needs it: this one's half until `uses` are over, then the other's
/// until it ends it.
pub(super) async fn outlive(mut halves: Halves, mut uses: Uses, signals: &Signals, machine: &str) {
    let done = async {
        uses.over().await;
        halves.asking.shutdown().await;
        while halves.answering.join_next().await.is_some() {}
    };
    if within_limit(done, signals).await.is_err() {
        tracing::info!(target: "rho_coding_agent::app::mesh::supervisor::connection", %machine, "closed an earlier connection to a linked machine that was still in use after REPLACED_LIMIT ({REPLACED_LIMIT:?})");
    }
}

/// `done`, unless the connection must end first; an error once
/// [`REPLACED_LIMIT`] passed.
async fn within_limit(
    done: impl Future<Output = ()>,
    signals: &Signals,
) -> Result<(), tokio::time::error::Elapsed> {
    tokio::time::timeout(REPLACED_LIMIT, async {
        tokio::select! {
            () = done => {}
            () = signals.ended() => {}
        }
    })
    .await
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod tests;
