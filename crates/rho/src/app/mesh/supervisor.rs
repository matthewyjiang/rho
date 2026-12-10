//! Keeping each link up: one live connection per linked machine, opened by
//! whichever of the two reaches the other, carrying requests both ways
//! (`docs/mesh.md`).
//!
//! [`Links`] is how the rest of the daemon reaches a linked machine:
//! [`Links::client`] answers a [`Client`] connected to that machine's
//! daemon as a linked machine, whichever side dialed, or why there is none
//! now ([`LinkUnavailable`]). The far daemon holds that client's calls to
//! what it lets this machine do, as it holds any linked machine's.
//!
//! How a link comes up and stays up:
//! - For each finished link whose bridge this machine knows, a dial loop
//!   dials while the two keep no connection, backing off from
//!   [`MIN_BACKOFF`] to [`MAX_BACKOFF`], and never gives up while the link
//!   is kept. It first checks that the far bridge serves the linked daemon,
//!   then opens its `/ws`, on which this daemon is the far one's client,
//!   and its `/peer`, on which the far daemon is this one's
//!   (`dial.rs`).
//! - A linked machine that dialed this one hands it its `/peer` through
//!   this machine's bridge, as a reverse channel ([`Links::accept_reverse`]),
//!   on which this daemon is the client.
//! - When both dial at once, each side keeps the connection whose dialer
//!   has the lower daemon id and closes the other, so the two keep the same
//!   one.
//! - A live connection is pinged every [`PING_INTERVAL`], which times the
//!   round trip; one silent for [`PING_TIMEOUT`] is closed, and dialed
//!   again.
//! - Once up, each side reports to the other what it lets it do
//!   ([`rho_protocol::methods::MESH_GRANT_REPORT`]), and again whenever it
//!   changes, so the other side's copy keeps up, even with a change made
//!   while the two were apart; and pushes the notices it owes the other's
//!   sessions, in order ([`Outbox::drain`]).
//! - A machine no longer linked, or whose bridge refuses this one's token
//!   as it unlinked this machine, is owed no notices ([`Outbox::keep_only`]),
//!   the highest of its notices taken here is forgotten
//!   (`Received::keep_only`), and the daemon hears it is gone ([`Gone`]).
//! - Before this machine sleeps or its daemon stops, it says goodbye to
//!   each machine it is connected to ([`Links::say_away`]), which then shows
//!   it asleep, not unreachable, at once: their connection may last until
//!   the machine sleeps. A new connection clears it, as does the machine
//!   still answering on that one a while later (`away.rs`). How each
//!   connection crosses the network is read from the overlay between the
//!   two ([`paths`]).
//!
//! The links are read from their store every [`STORE_POLL`], as the bridge
//! finishes a link in its own process, and at once when this daemon changes
//! them ([`Links::refresh`]).

use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

use rho_protocol::{
    methods::{MeshGrantReport, MeshPing, MeshUnlinked, Method},
    AwayReason, BridgeUrl, Client, ClientEnvironment, ClientError, DaemonId, DaemonIdentity,
    LinkGrant, LinkOpener, LinkPath, LinkState, MeshGrantReportParams, MeshPingParams,
    MeshUnlinkedParams,
};
use rho_sdk::CancellationToken;
use serde_json::{Map, Value};
use tokio::{
    sync::{watch, Notify},
    task::AbortHandle,
};

use self::away::Away;
use super::{
    dial::{self, DialFailed, Opened},
    dial_budget::DialBudget,
    identity::ThisMachine,
    outbox::Outbox,
    received::Received,
    routes::SessionRoutes,
    store::{DialToken, LinkSet, Unlinker},
};
use crate::{app::pull_requests::unix_ms, daemon::reverse::ReverseStream};

/// The first wait before dialing again after a dial failed, doubled after
/// each failure up to [`MAX_BACKOFF`], and the least time between two
/// dials of one link.
const MIN_BACKOFF: Duration = Duration::from_secs(2);

/// The longest wait between two dials of one link.
//
// A machine that wakes is dialed within a minute, though it usually dials
// first: the design's "2 s to 60 s, never giving up".
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// How often the links are read from their store.
//
// As often as the bridge reads its tokens to cut off a revoked one
// (`daemon_http::server::RECHECK_INTERVAL`): a read took 16 µs from the
// file credential store and 0.52 ms from the OS one, so a link the bridge
// finished is dialed within 5 s at a cost of 0.01 % of one core at most.
const STORE_POLL: Duration = Duration::from_secs(5);

/// How often a live connection is pinged.
//
// The bridge's keepalive interval (`daemon_http::bridge::PING_INTERVAL`),
// half the idle timeout common proxies default to.
const PING_INTERVAL: Duration = Duration::from_secs(30);

/// The longest a ping waits for its answer before its connection is taken
/// for dead and dialed again.
//
// On a live but lossy link, silence is TCP's retransmission backoff: the
// bridge measured 34.0 s of it at most over 4 flows at 3.1 % loss and a
// 760 ms round trip (`daemon_http::bridge::IDLE_TIMEOUT`). 60 s rides that
// out, and a machine that went to sleep shows unreachable within
// PING_INTERVAL + PING_TIMEOUT, 90 s, of its last answer.
const PING_TIMEOUT: Duration = Duration::from_secs(60);

/// The longest this machine waits for a linked machine to answer what it
/// tells it about the link: an unlink, or a grant.
//
// A person waits on an unlink. The far daemon answers from its link store,
// within a millisecond (`STORE_POLL`), plus a relayed NetBird round trip of
// a few hundred; past 10 s the link is as good as down, and the other side
// learns when it next reaches this one.
const TELL_TIMEOUT: Duration = Duration::from_secs(10);

/// The least time the two stay connected after a dial that opened a
/// connection, for it to count as one that worked, which starts the next
/// wait over at [`MIN_BACKOFF`].
//
// One ping interval: a connection the far side refuses, as when it keeps
// one the lower id opened that this side took for dead, closes within a
// round trip, and would otherwise be dialed again every MIN_BACKOFF.
const MIN_HELD: Duration = PING_INTERVAL;

/// Reads the links from the store they are kept in. Blocking.
pub(crate) type LoadLinks = Arc<dyn Fn() -> anyhow::Result<LinkSet> + Send + Sync>;

/// Hears that a linked machine is gone, as `Unlinker` says: no longer kept
/// in the store, which this machine's unlink does, or refusing this
/// machine's token, as one that unlinked this machine while the two were
/// apart. Called again for a machine it heard of before, as once refused
/// and then unlinked here too, so it must do nothing twice. Blocking, but
/// brief: it is called on the async workers.
pub(crate) type Gone = Arc<dyn Fn(DaemonIdentity, Unlinker) + Send + Sync>;

/// The links this daemon keeps up. Cloning shares them.
#[derive(Clone)]
pub(crate) struct Links(Arc<Inner>);

struct Inner {
    this: ThisMachine,
    load: LoadLinks,
    /// The notices this machine owes each linked machine, which each live
    /// connection pushes.
    outbox: Outbox,
    /// What this machine took of each linked machine's notices, which
    /// forgets a machine no longer linked as the links are read.
    received: Received,
    gone: Gone,
    /// What a linked machine's sessions here get as their environment, as
    /// the bridge gives a linked machine its own: this process's.
    host_env: Map<String, Value>,
    /// How long each step of a dial, or of taking a reverse channel, waits.
    budget: DialBudget,
    peers: Mutex<Peers>,
    refresh: Notify,
    /// Has the paths read now, as a connection came up.
    read_paths: Notify,
    stop: CancellationToken,
    next_live: AtomicU64,
    /// Numbers each read of the store, so a read that ends after a later
    /// one never undoes it.
    next_load: AtomicU64,
}

/// The linked machines, as the supervisor keeps them.
#[derive(Default)]
struct Peers {
    by_id: HashMap<DaemonId, Peer>,
    /// The number of the read of the store they were last kept as.
    loaded: u64,
}

/// One linked machine, as the supervisor keeps it.
struct Peer {
    /// Its daemon's id, with what this machine calls it.
    identity: DaemonIdentity,
    /// Where this machine dials it, and with what, as the store last said;
    /// none while this machine knows no bridge of it.
    dial: Option<(String, DialToken)>,
    /// The dial loop, while `dial` is set.
    dialing: Option<AbortHandle>,
    /// Whether the two are connected; set only through [`Peer::set`].
    conn: Conn,
    /// Unix seconds when it last answered.
    last_seen: Option<u64>,
    /// How its connection last crossed the network, if the overlay said.
    path: Option<LinkPath>,
    /// Whether a connection is live, which a dial loop waits on.
    up: watch::Sender<bool>,
    /// What this machine lets it do here, which each live connection
    /// reports to it, at once and on each change ([`report_grants`]).
    grant: watch::Sender<LinkGrant>,
}

/// Whether a linked machine and this one are connected.
enum Conn {
    Live(Live),
    Down(Down),
}

/// How a linked machine is while the two keep no connection it may use:
/// none at all, or one whose machine said it is going away
/// ([`Conn::usable`]).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Down {
    /// The two have not connected since this daemon started or the link's
    /// bridge changed, and no dial has failed since.
    Connecting,
    /// Said at `since` it was going away, as `reason` says: quiet since,
    /// or about to be, over a connection that lasts until it goes.
    Asleep { since: u64, reason: AwayReason },
    /// Quiet since `since`.
    Unreachable { since: u64 },
    /// Its rho, of `version`, can't keep a link.
    NeedsUpdate { version: String },
    /// Its bridge refused the link's token since `since`: it unlinked this
    /// machine.
    Unlinked { since: u64 },
}

/// A live connection to a linked machine.
struct Live {
    /// Tells this connection from the next, as each ends on its own.
    id: u64,
    client: Arc<Client>,
    /// Where the connection's session notifications go.
    routes: Arc<SessionRoutes>,
    opened_by: LinkOpener,
    /// The daemon that dialed: this one or the peer.
    dialer: DaemonId,
    since: u64,
    rtt_ms: Option<u64>,
    /// That it said it is going away: it shows asleep from then on, unless
    /// it still answers on this connection a while later, and stays asleep
    /// once the connection ends.
    away: Option<Away>,
    /// Ends the connection, every part of it.
    close: CancellationToken,
}

/// Whether a linked machine and this one are connected, for
/// `rho/mesh/list`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkView {
    pub(crate) state: LinkState,
    pub(crate) opened_by: Option<LinkOpener>,
    pub(crate) last_seen: Option<u64>,
    pub(crate) path: Option<LinkPath>,
}

/// A live connection to a linked machine's daemon, as session control uses
/// it ([`Links::link`]): its client, and the route of each session it
/// observes there.
#[derive(Clone)]
pub(crate) struct PeerLink {
    pub(crate) client: Arc<Client>,
    pub(crate) routes: Arc<SessionRoutes>,
}

/// Why [`Links::client`] has no connection to a machine now. Each names the
/// machine as this one calls it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum LinkUnavailable {
    #[error("no machine linked with this one has the id {0}")]
    NotLinked(DaemonId),
    #[error("{machine} is not connected yet; try again in a moment")]
    Connecting { machine: String },
    #[error("{machine} has not connected since this daemon started, and only it dials, as this machine knows no bridge of it")]
    NotDialed { machine: String },
    #[error("{machine} is asleep (since {})", moment(*.since))]
    Asleep { machine: String, since: u64 },
    #[error("rho stopped on {machine} (since {})", moment(*.since))]
    Stopped { machine: String, since: u64 },
    /// It said it was going away for a reason this rho doesn't know.
    #[error("{machine} went away (since {})", moment(*.since))]
    Away { machine: String, since: u64 },
    #[error("{machine} is unreachable (link down since {})", moment(*.since))]
    Unreachable { machine: String, since: u64 },
    #[error("{machine} runs rho {version}, which can't keep a link with this machine; update rho on {machine}")]
    NeedsUpdate { machine: String, version: String },
    #[error("{machine} unlinked this machine (refused since {})", moment(*.since))]
    Unlinked { machine: String, since: u64 },
    /// This daemon has not read its links since it started, so it cannot
    /// tell whether a machine is linked with it.
    #[error("this machine's rho has not read its links since it started; try again in a moment")]
    NotReadYet,
}

/// Unix seconds `since`, for a person.
fn moment(since: u64) -> String {
    let at = std::time::UNIX_EPOCH + Duration::from_secs(since);
    humantime::format_rfc3339_seconds(at).to_string()
}

fn unix_now() -> u64 {
    unix_ms() / 1000
}

/// Whether a new connection opened by `new` replaces the live one opened by
/// `existing`: each side keeps the one whose dialer has the lower daemon
/// id, so the two keep the same one, and of two opened by the same daemon
/// the newer, as that daemon dials only once it took the older for dead.
fn replaces(new: &DaemonId, existing: &DaemonId) -> bool {
    new <= existing
}

impl Links {
    /// The links of the daemon `this`, read with `load`, none of them kept
    /// up before [`Self::keep_up`] runs; each connection pushes `outbox`'s
    /// notices for its machine, `received` forgets each machine no longer
    /// linked, and `gone` hears of each machine gone.
    pub(crate) fn new(
        this: ThisMachine,
        load: LoadLinks,
        outbox: Outbox,
        received: Received,
        gone: Gone,
    ) -> Self {
        let host_env = ClientEnvironment::of_this_process()
            .into_iter()
            .map(|(name, value)| (name, Value::String(value)))
            .collect();
        Self(Arc::new(Inner {
            this,
            load,
            outbox,
            received,
            gone,
            host_env,
            budget: DialBudget::of_this_process(),
            peers: Mutex::new(Peers::default()),
            refresh: Notify::new(),
            read_paths: Notify::new(),
            stop: CancellationToken::new(),
            next_live: AtomicU64::new(1),
            next_load: AtomicU64::new(1),
        }))
    }

    /// Keeps every link up until [`Self::stop`]: reads the links every
    /// [`STORE_POLL`] and on [`Self::refresh`], dialing the new ones and
    /// closing those no longer kept, and reads how the live ones cross the
    /// network ([`Self::keep_paths`]).
    pub(crate) async fn keep_up(&self) {
        tokio::join!(self.keep_links(), self.keep_paths());
    }

    async fn keep_links(&self) {
        let mut failing: Option<String> = None;
        loop {
            let refreshed = self.0.refresh.notified();
            tokio::pin!(refreshed);
            refreshed.as_mut().enable();
            match self.reload().await {
                Ok(()) => failing = None,
                Err(error) => {
                    let error = format!("{error:#}");
                    if failing.as_ref() != Some(&error) {
                        tracing::warn!(%error, "could not read the machine links to keep them up");
                    }
                    failing = Some(error);
                }
            }
            tokio::select! {
                () = self.0.stop.cancelled() => return,
                () = tokio::time::sleep(STORE_POLL) => {}
                () = refreshed => {}
            }
        }
    }

    /// Has [`Self::keep_up`] read the links again now, as after this daemon
    /// changed them.
    pub(crate) fn refresh(&self) {
        self.0.refresh.notify_one();
    }

    /// Closes every connection and stops dialing, for good.
    pub(crate) fn stop(&self) {
        // Before the lock, which `reconcile` checks it under, so no read of
        // the store keeps a link up once this returns.
        self.0.stop.cancel();
        for (_, peer) in self.peers().by_id.drain() {
            peer.forget();
        }
    }

    /// A client connected to linked machine `machine`'s daemon, as a linked
    /// machine, or why there is none now, including for one that said it is
    /// going away while its connection lasts. It holds while the connection
    /// lasts; one that ended fails each request with
    /// [`ClientError::Closed`], and the next call here answers the
    /// connection that replaced it, if any.
    pub(crate) fn client(&self, machine: &DaemonId) -> Result<Arc<Client>, LinkUnavailable> {
        self.link(machine).map(|link| link.client)
    }

    /// [`Self::client`], with the routes of its session notifications, for
    /// observing a session there.
    pub(crate) fn link(&self, machine: &DaemonId) -> Result<PeerLink, LinkUnavailable> {
        let peers = self.peers();
        let Some(peer) = peers.by_id.get(machine) else {
            return Err(LinkUnavailable::NotLinked(machine.clone()));
        };
        match peer.conn.usable() {
            Ok(live) => Ok(PeerLink {
                client: Arc::clone(&live.client),
                routes: Arc::clone(&live.routes),
            }),
            Err(Down::Connecting) if peer.dial.is_none() => Err(LinkUnavailable::NotDialed {
                machine: peer.identity.name.clone(),
            }),
            Err(down) => Err(down.unavailable(peer.identity.name.clone())),
        }
    }

    /// Whether the supervisor has read the links once since it started,
    /// so a machine [`Self::find`] does not find is linked no more.
    pub(crate) fn have_read(&self) -> bool {
        self.peers().loaded > 0
    }

    /// The linked machine `machine` names: by its daemon's id, or by what
    /// this machine calls it. `None` while the supervisor keeps no such
    /// link, as before it first read the links ([`Self::have_read`]).
    pub(crate) fn find(&self, machine: &str) -> Option<DaemonIdentity> {
        let peers = self.peers();
        let by_id = DaemonId::new(machine)
            .ok()
            .and_then(|id| peers.by_id.get(&id));
        by_id
            .or_else(|| {
                peers
                    .by_id
                    .values()
                    .find(|peer| peer.identity.name == machine)
            })
            .map(|peer| peer.identity.clone())
    }

    /// Every linked machine the supervisor keeps, by name.
    pub(crate) fn machines(&self) -> Vec<DaemonIdentity> {
        let mut machines: Vec<DaemonIdentity> = self
            .peers()
            .by_id
            .values()
            .map(|peer| peer.identity.clone())
            .collect();
        machines.sort_by(|left, right| left.name.cmp(&right.name));
        machines
    }

    /// Tells linked machine `machine`, over the live link, that this
    /// machine unlinked it, waiting at most [`TELL_TIMEOUT`]: whether it
    /// heard, and forgot this machine. One that said it is going away is
    /// not told, as it may not answer: it learns when it next reaches this
    /// one.
    pub(crate) async fn tell_unlinked(&self, machine: &DaemonId) -> bool {
        let Ok(client) = self.client(machine) else {
            return false;
        };
        tell::<MeshUnlinked>(&client, &MeshUnlinkedParams::default())
            .await
            .is_some()
    }

    /// Whether linked machine `machine` and this one are connected now:
    /// connecting while the supervisor has not read its link yet.
    pub(crate) fn view(&self, machine: &DaemonId) -> LinkView {
        let peers = self.peers();
        let Some(peer) = peers.by_id.get(machine) else {
            return LinkView {
                state: LinkState::Connecting,
                opened_by: None,
                last_seen: None,
                path: None,
            };
        };
        let (state, opened_by) = match peer.conn.usable() {
            Ok(live) => (
                LinkState::Online {
                    since: live.since,
                    rtt_ms: live.rtt_ms,
                },
                Some(live.opened_by),
            ),
            Err(down) => (down.state(), None),
        };
        LinkView {
            state,
            opened_by,
            last_seen: peer.last_seen,
            path: peer.path,
        }
    }

    /// Closes every live connection, which each dial loop then dials again:
    /// after this machine slept, a connection may be dead without either
    /// side seeing it until a ping goes unanswered.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn redial(&self) {
        for peer in self.peers().by_id.values() {
            if let Conn::Live(live) = &peer.conn {
                live.close.cancel();
            }
        }
    }

    /// Takes a reverse channel this machine's bridge opened for `peer`,
    /// which dialed it: once `peer`'s daemon answers on it as `peer`, it is
    /// this daemon's connection to `peer`, unless one opened by a lower
    /// daemon id is up.
    pub(crate) fn accept_reverse(&self, peer: DaemonIdentity, stream: ReverseStream) {
        let links = self.clone();
        tokio::spawn(async move {
            if let Err(why) = links.reverse(&peer, stream).await {
                tracing::info!(machine = %peer.name, daemon = %peer.id, %why, "refused a linked machine's connection");
            }
        });
    }

    async fn reverse(&self, peer: &DaemonIdentity, stream: ReverseStream) -> Result<(), String> {
        if !self.is_linked(&peer.id) {
            // The bridge may have finished the link since the last read.
            self.reload().await.map_err(|error| format!("{error:#}"))?;
            if !self.is_linked(&peer.id) {
                return Err("it is not linked with this machine".to_owned());
            }
        }
        let opened = dial::accept(stream, peer, self.0.budget)
            .await
            .map_err(|failed| failed.to_string())?;
        self.install(&peer.id, opened);
        Ok(())
    }

    fn peers(&self) -> MutexGuard<'_, Peers> {
        self.0.peers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_linked(&self, machine: &DaemonId) -> bool {
        self.peers().by_id.contains_key(machine)
    }

    async fn reload(&self) -> anyhow::Result<()> {
        let load = Arc::clone(&self.0.load);
        let number = self.0.next_load.fetch_add(1, Ordering::Relaxed);
        let links = tokio::task::spawn_blocking(move || load()).await??;
        self.reconcile(&links, number);
        Ok(())
    }

    /// Keeps up the finished links in `links`, read of the store as its
    /// `number`th read, and no other: dials each new one this machine knows
    /// a bridge of, and forgets each no longer kept, closing its
    /// connection. A read older than the last kept changes nothing.
    fn reconcile(&self, links: &LinkSet, number: u64) {
        let mut peers = self.peers();
        if self.0.stop.is_cancelled() || number < peers.loaded {
            return;
        }
        peers.loaded = number;
        let kept: HashMap<&DaemonId, _> = links.kept().map(|link| (&link.peer.id, link)).collect();
        let mut gone = Vec::new();
        peers.by_id.retain(|id, peer| {
            let keep = kept.contains_key(id);
            if !keep {
                peer.forget();
                gone.push(peer.identity.clone());
            }
            keep
        });
        for (id, link) in kept {
            let identity = DaemonIdentity::new(id.clone(), link.name.clone());
            let dial = link.url.clone().zip(link.dial_token().cloned());
            let peer = peers
                .by_id
                .entry(id.clone())
                .or_insert_with(|| Peer::new(identity.clone(), link.may_here.clone()));
            peer.identity = identity;
            peer.grant.send_if_modified(|grant| {
                let changed = *grant != link.may_here;
                if changed {
                    grant.clone_from(&link.may_here);
                }
                changed
            });
            if peer.dial != dial {
                if let Some(dialing) = peer.dialing.take() {
                    dialing.abort();
                }
                if let Conn::Down(_) = peer.conn {
                    peer.set(Conn::Down(Down::Connecting));
                }
                // Of the old bridge's host.
                peer.path = None;
                peer.dialing = dial.clone().map(|(url, token)| {
                    let links = self.clone();
                    let id = id.clone();
                    tokio::spawn(async move { links.dial_loop(id, url, token).await })
                        .abort_handle()
                });
                peer.dial = dial;
            }
        }
        let linked = owed_notices(&peers);
        self.0.received.keep_only(&linked);
        self.0.outbox.keep_only(linked);
        drop(peers);
        for identity in gone {
            (self.0.gone)(identity, Unlinker::ThisMachine);
        }
    }

    /// Dials linked machine `id` at `url` with `token` whenever the two
    /// keep no connection, backing off between failures: a dial after which
    /// the two stayed connected for less than [`MIN_HELD`] counts as one.
    async fn dial_loop(self, id: DaemonId, url: String, token: DialToken) {
        let Some(mut up) = self.peers().by_id.get(&id).map(|peer| peer.up.subscribe()) else {
            return;
        };
        let url = match url.parse::<BridgeUrl>() {
            Ok(url) => url,
            Err(error) => {
                self.note_down(
                    &id,
                    DialFailed::Unreachable(format!("{url} is not a bridge's address: {error}")),
                );
                return;
            }
        };
        let mut backoff = MIN_BACKOFF;
        loop {
            if up.wait_for(|up| !up).await.is_err() {
                return;
            }
            let held = match self.dial(&id, &url, &token).await {
                Ok(()) => {
                    let opened = Instant::now();
                    if up.wait_for(|up| !up).await.is_err() {
                        return;
                    }
                    opened.elapsed() >= MIN_HELD
                }
                Err(failed) => {
                    self.note_down(&id, failed);
                    false
                }
            };
            let wait = if held {
                backoff = MIN_BACKOFF;
                MIN_BACKOFF
            } else {
                let wait = backoff;
                backoff = (backoff * 2).min(MAX_BACKOFF);
                wait
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// Dials linked machine `id` once and keeps the connection as the
    /// link, unless one opened by a lower daemon id is up by then.
    async fn dial(
        &self,
        id: &DaemonId,
        url: &BridgeUrl,
        token: &DialToken,
    ) -> Result<(), DialFailed> {
        let Some(identity) = self.peers().by_id.get(id).map(|peer| peer.identity.clone()) else {
            return Ok(());
        };
        let this = self.0.this.identity().id;
        let opened = dial::connect(
            url,
            &identity,
            token,
            &this,
            &self.0.host_env,
            self.0.budget,
        )
        .await?;
        self.install(id, opened);
        Ok(())
    }

    /// Keeps `opened` as the connection to `id`, unless the live one stays
    /// ([`replaces`]), and `opened` is closed.
    fn install(&self, id: &DaemonId, opened: Opened) {
        let Opened {
            client,
            notifications,
            opened_by,
            dialer,
            mut parts,
            close,
        } = opened;
        let client = Arc::new(client);
        let routes = Arc::new(SessionRoutes::default());
        let live_id = self.0.next_live.fetch_add(1, Ordering::Relaxed);
        {
            let mut peers = self.peers();
            let Some(peer) = peers.by_id.get_mut(id) else {
                return;
            };
            if let Conn::Live(existing) = &peer.conn {
                if !replaces(&dialer, &existing.dialer) {
                    tracing::debug!(machine = %peer.identity.name, "closed a second connection to a linked machine, keeping the one the lower id opened");
                    return;
                }
                existing.close.cancel();
            }
            let now = unix_now();
            tracing::info!(machine = %peer.identity.name, daemon = %id, ?opened_by, "linked machine online");
            parts.spawn(report_grants(Arc::clone(&client), peer.grant.subscribe()));
            parts.spawn({
                let (outbox, id) = (self.0.outbox.clone(), id.clone());
                let client = Arc::clone(&client);
                async move { outbox.drain(id, client).await }
            });
            peer.set(Conn::Live(Live {
                id: live_id,
                client: Arc::clone(&client),
                routes: Arc::clone(&routes),
                opened_by,
                dialer,
                since: now,
                rtt_ms: None,
                away: None,
                close: close.clone(),
            }));
            peer.last_seen = Some(now);
        }
        self.0.read_paths.notify_one();
        parts.spawn(routes.serve(notifications));
        parts.spawn({
            let (links, id) = (self.clone(), id.clone());
            async move { links.ping(&id, live_id, &client).await }
        });
        let links = self.clone();
        let id = id.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = parts.join_next() => {}
                () = close.cancelled() => {}
                () = links.0.stop.cancelled() => {}
            }
            close.cancel();
            parts.abort_all();
            links.ended(&id, live_id);
        });
    }

    /// Notes that connection `live_id` to `id` ended, unless another
    /// replaced it.
    fn ended(&self, id: &DaemonId, live_id: u64) {
        let mut peers = self.peers();
        let Some(peer) = peers.by_id.get_mut(id) else {
            return;
        };
        let down = match &peer.conn {
            Conn::Live(live) if live.id == live_id => live.away.map_or_else(
                || Down::Unreachable { since: unix_now() },
                |away| away.down(),
            ),
            Conn::Live(_) | Conn::Down(_) => return,
        };
        tracing::info!(machine = %peer.identity.name, daemon = %id, ?down, "linked machine offline");
        peer.set(Conn::Down(down));
    }

    /// Notes why a dial to `id` reached no link, keeping when it went
    /// quiet: logged when that changes how it is.
    fn note_down(&self, id: &DaemonId, failed: DialFailed) {
        let now = unix_now();
        let mut peers = self.peers();
        let Some(peer) = peers.by_id.get_mut(id) else {
            return;
        };
        // A connection the other side dialed came up meanwhile.
        let Conn::Down(current) = &peer.conn else {
            return;
        };
        let down = current.after(&failed, now);
        let (machine, why) = (&peer.identity.name, failed.to_string());
        let changed = std::mem::discriminant(&down) != std::mem::discriminant(current);
        if changed {
            tracing::info!(%machine, daemon = %id, %why, "could not reach a linked machine");
        } else {
            tracing::debug!(%machine, daemon = %id, %why, "could not reach a linked machine");
        }
        let refused = changed && matches!(down, Down::Unlinked { .. });
        let identity = peer.identity.clone();
        peer.set(Conn::Down(down));
        if !refused {
            return;
        }
        self.0.outbox.keep_only(owed_notices(&peers));
        drop(peers);
        (self.0.gone)(identity, Unlinker::Peer);
    }

    /// Pings `client`, connection `live_id` to `id`, every
    /// [`PING_INTERVAL`], first at once, keeping the round trip; returns
    /// once one goes unanswered ([`answers`]).
    async fn ping(&self, id: &DaemonId, live_id: u64, client: &Client) {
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
async fn answers(client: &Client) -> bool {
    let answered = tokio::time::timeout(
        PING_TIMEOUT,
        client.request::<MeshPing>(&MeshPingParams::default()),
    )
    .await;
    matches!(answered, Ok(Ok(_) | Err(ClientError::Rpc { .. })))
}

/// The linked machines owed notices: every one kept, but one whose bridge
/// refuses this machine's token, as it unlinked this machine.
fn owed_notices(peers: &Peers) -> HashSet<DaemonId> {
    peers
        .by_id
        .iter()
        .filter(|(_, peer)| !matches!(peer.conn, Conn::Down(Down::Unlinked { .. })))
        .map(|(id, _)| id.clone())
        .collect()
}

/// Reports `grant`, what this machine lets a linked machine do here, over
/// `client`, its connection, at once and again on each change, best
/// effort: one the far side did not take is reported again with the next
/// change or connection. Returns once the machine is forgotten.
async fn report_grants(client: Arc<Client>, mut grant: watch::Receiver<LinkGrant>) {
    loop {
        let reported = grant.borrow_and_update().clone();
        tell::<MeshGrantReport>(&client, &MeshGrantReportParams::new(&reported)).await;
        if grant.changed().await.is_err() {
            return;
        }
    }
}

/// Sends `params` over `client`, a linked machine's connection, waiting at
/// most [`TELL_TIMEOUT`]: its answer, or none, logged.
async fn tell<M: Method>(client: &Client, params: &M::Params) -> Option<M::Result> {
    match tokio::time::timeout(TELL_TIMEOUT, client.request::<M>(params)).await {
        Ok(Ok(answer)) => Some(answer),
        Ok(Err(error)) => {
            tracing::info!(method = M::NAME, %error, "a linked machine refused what this one told it");
            None
        }
        Err(_) => {
            tracing::info!(
                method = M::NAME,
                "a linked machine did not answer within TELL_TIMEOUT ({TELL_TIMEOUT:?})"
            );
            None
        }
    }
}

impl Conn {
    /// The connection the two may use, or how the machine is without one: a
    /// live connection whose machine said it is going away counts as down,
    /// asleep, though it may last until the machine sleeps or stops.
    fn usable(&self) -> Result<&Live, Down> {
        match self {
            Self::Live(Live {
                away: Some(away), ..
            }) => Err(away.down()),
            Self::Live(live) => Ok(live),
            Self::Down(down) => Err(down.clone()),
        }
    }
}

impl Peer {
    /// Linked machine `identity`, which may do `grant` here, connecting.
    fn new(identity: DaemonIdentity, grant: LinkGrant) -> Self {
        Self {
            identity,
            dial: None,
            dialing: None,
            conn: Conn::Down(Down::Connecting),
            last_seen: None,
            path: None,
            up: watch::Sender::new(false),
            grant: watch::Sender::new(grant),
        }
    }

    /// Sets whether the two are connected, waking a dial loop waiting on
    /// it.
    fn set(&mut self, conn: Conn) {
        self.up.send_replace(matches!(conn, Conn::Live(_)));
        self.conn = conn;
    }

    /// Stops dialing it and closes its connection, as it is no longer
    /// linked.
    fn forget(&self) {
        if let Some(dialing) = &self.dialing {
            dialing.abort();
        }
        if let Conn::Live(live) = &self.conn {
            live.close.cancel();
        }
    }
}

impl Down {
    /// How it is once a dial failed, as `failed` says, at `now`, having
    /// been as `self` says: since when it went quiet, it said it was going
    /// away, or its bridge first refused this machine stays as it was.
    fn after(&self, failed: &DialFailed, now: u64) -> Self {
        match (failed, self) {
            // Stays asleep while dials fail, as it said it would be.
            // A bridge that went silent is as unreachable as one that
            // can't be reached.
            (
                DialFailed::Unreachable(_) | DialFailed::Stalled { .. },
                Self::Asleep { since, reason },
            ) => Self::Asleep {
                since: *since,
                reason: *reason,
            },
            (
                DialFailed::Unreachable(_) | DialFailed::Stalled { .. },
                Self::Unreachable { since },
            ) => Self::Unreachable { since: *since },
            (DialFailed::Unreachable(_) | DialFailed::Stalled { .. }, _) => {
                Self::Unreachable { since: now }
            }
            (DialFailed::Refused, Self::Unlinked { since }) => Self::Unlinked { since: *since },
            (DialFailed::Refused, _) => Self::Unlinked { since: now },
            (DialFailed::Outdated { version }, _) => Self::NeedsUpdate {
                version: version
                    .clone()
                    .unwrap_or_else(|| "from before rho kept links up".to_owned()),
            },
        }
    }

    /// How `rho/mesh/list` shows it.
    fn state(&self) -> LinkState {
        match self.clone() {
            Self::Connecting => LinkState::Connecting,
            Self::Asleep { since, reason } => LinkState::Asleep { since, reason },
            Self::Unreachable { since } => LinkState::Unreachable { since },
            Self::NeedsUpdate { version } => LinkState::NeedsUpdate { version },
            Self::Unlinked { since } => LinkState::Unlinked { since },
        }
    }

    /// Why there is no client of the machine this one calls `machine`.
    fn unavailable(&self, machine: String) -> LinkUnavailable {
        match self.clone() {
            Self::Connecting => LinkUnavailable::Connecting { machine },
            Self::Asleep { since, reason } => match reason {
                AwayReason::Sleep => LinkUnavailable::Asleep { machine, since },
                AwayReason::Stopping => LinkUnavailable::Stopped { machine, since },
                _ => LinkUnavailable::Away { machine, since },
            },
            Self::Unreachable { since } => LinkUnavailable::Unreachable { machine, since },
            Self::NeedsUpdate { version } => LinkUnavailable::NeedsUpdate { machine, version },
            Self::Unlinked { since } => LinkUnavailable::Unlinked { machine, since },
        }
    }
}

mod away;
mod paths;

#[cfg(test)]
#[path = "supervisor_tests.rs"]
mod tests;
