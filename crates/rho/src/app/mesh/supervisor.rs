//! Keeping each link up: one live connection per linked machine, opened by
//! whichever of the two reaches the other, carrying requests both ways
//! (`docs/mesh.md`).
//!
//! [`Links`] is how the rest of the daemon reaches a linked machine:
//! [`Links::link`] answers a [`Client`] connected to that machine's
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
//!   has the lower daemon id and gives the other up, so the two keep the
//!   same one. What still runs on the one given up finishes on it, and one
//!   the other side gave up gives way to any (`supervisor/connection.rs`).
//! - A live connection is pinged every [`PING_INTERVAL`], which times the
//!   round trip; one silent for [`PING_TIMEOUT`] is closed, and dialed
//!   again.
//! - Once up, each side reports to the other what it lets it do
//!   ([`rho_protocol::methods::MESH_GRANT_REPORT`]), with whether it takes
//!   the other's vouches for devices (`vouch.rs`), and again whenever
//!   either changes, so the other side's copy keeps up, even with a change made
//!   while the two were apart; and pushes the commands it owes the other,
//!   and the notices it owes the other's sessions, in order
//!   ([`Outbox::drain`]). The daemon's own exchange runs over it too
//!   ([`Exchange`]), and hears whenever any machine's grant here changes.
//! - A machine no longer linked, or whose bridge refuses this one's token
//!   as it unlinked this machine, is owed no notices ([`Outbox::keep_only`]),
//!   the highest of its notices taken here is forgotten
//!   (`Received::keep_only`), and the daemon hears it is gone ([`Gone`]).
//! - Before this machine sleeps or its daemon stops, it says goodbye to
//!   each machine it is connected to ([`Links::say_away`]), which then shows
//!   it asleep, not unreachable, at once: their connection may last until
//!   the machine sleeps. A new connection clears it, unless it reaches the
//!   same daemon that said it is stopping, as does the machine still
//!   answering on that one a while later (`away.rs`). How each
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
    methods::{MeshPing, MeshUnlinked},
    BridgeUrl, Client, ClientEnvironment, ClientError, DaemonId, DaemonIdentity, LinkOpener,
    LinkPath, LinkState, MeshPingParams, MeshUnlinkedParams,
};
use rho_sdk::CancellationToken;
use serde_json::{Map, Value};
use tokio::{
    sync::{watch, Notify},
    task::{AbortHandle, JoinSet},
};

pub(super) use self::connection::Halves;
pub(crate) use self::connection::PeerLink;
pub(crate) use self::exchange::{Exchange, Exchanging};
pub(crate) use self::tell::{ask, TELL_TIMEOUT};
use self::tell::{report_grants, tell, Report};
use self::{
    away::Away,
    connection::{carry, outlive, Signals, Stopped},
    down::Down,
    exchange::Grants,
};
use super::{
    dial::{self, DialFailed, Opened},
    dial_budget::DialBudget,
    identity::ThisMachine,
    outbox::Outbox,
    received::Received,
    routes::SessionRoutes,
    store::{DialToken, LinkSet, Unlinker},
    vouch,
};
use crate::{
    app::{daemon_http::host_environment, pull_requests::unix_ms},
    daemon::reverse::ReverseStream,
};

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

/// The least time the two stay connected after a dial that opened a
/// connection, for it to count as one that worked, which starts the next
/// wait over at [`MIN_BACKOFF`].
//
// One ping interval: a connection the far side refuses, as when it keeps
// one the lower id opened that this side took for dead, is given up within
// a round trip, and would otherwise be dialed again every MIN_BACKOFF.
const MIN_HELD: Duration = PING_INTERVAL;

/// Reads the links from the store they are kept in, with whether this
/// machine accepts vouched devices now. Blocking.
pub(crate) type LoadLinks = Arc<dyn Fn() -> anyhow::Result<Loaded> + Send + Sync>;

/// What [`LoadLinks`] reads.
pub(crate) struct Loaded {
    pub(crate) links: LinkSet,
    /// Whether this machine's setting accepts vouched devices
    /// ([`vouch::accepted`]).
    pub(crate) vouches_accepted: bool,
}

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
    exchange: Exchange,
    /// What this machine lets each linked machine do here, which each
    /// exchange watches.
    grants: watch::Sender<Grants>,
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

impl Peers {
    /// See [`Links::lookup`].
    fn lookup(&self, machine: &str) -> Result<Option<DaemonIdentity>, LinkUnavailable> {
        let by_id = DaemonId::new(machine)
            .ok()
            .and_then(|id| self.by_id.get(&id));
        let found = by_id
            .or_else(|| {
                self.by_id
                    .values()
                    .find(|peer| peer.identity.name == machine)
            })
            .map(|peer| peer.identity.clone());
        match found {
            None => self.read().map(|()| None),
            found => Ok(found),
        }
    }

    /// See [`Links::read`].
    fn read(&self) -> Result<(), LinkUnavailable> {
        if self.loaded == 0 {
            return Err(LinkUnavailable::NotReadYet);
        }
        Ok(())
    }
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
    /// Its last goodbye, which outlasts the connection it came on, as it may
    /// hold for the next ([`Away::holds_for`]).
    goodbye: Option<Away>,
    /// Unix seconds when it last answered.
    last_seen: Option<u64>,
    /// How its connection last crossed the network, if the overlay said.
    path: Option<LinkPath>,
    /// Whether the two keep a connection neither gave up; a dial loop dials
    /// while they keep none.
    up: watch::Sender<bool>,
    /// What this machine lets it do here, and whether it takes its
    /// vouches, which each live connection reports to it, at once and on
    /// each change ([`report_grants`]).
    report: watch::Sender<Report>,
    /// Ends every connection to it, a replaced one too, once it is no
    /// longer linked.
    forgotten: CancellationToken,
}

/// Whether a linked machine and this one are connected.
enum Conn {
    Live(Live),
    Down(Down),
}

/// A live connection to a linked machine.
struct Live {
    /// Tells this connection from the next, as each ends on its own.
    id: u64,
    link: PeerLink,
    opened_by: LinkOpener,
    /// The daemon that dialed: this one or the peer.
    dialer: DaemonId,
    /// The process of the other daemon it reaches.
    pid: u32,
    since: u64,
    rtt_ms: Option<u64>,
    /// That it said it is going away: it shows asleep from then on, unless
    /// it still answers on this connection a while later, and stays asleep
    /// once the connection ends.
    away: Option<Away>,
    /// The other daemon asks on it no more, so any other connection
    /// replaces it ([`Links::given_up`]).
    given_up: bool,
    signals: Signals,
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

pub(super) fn unix_now() -> u64 {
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
    /// linked, `gone` hears of each machine gone, and `exchange` runs over
    /// each connection while it is the link.
    pub(crate) fn new(
        this: ThisMachine,
        load: LoadLinks,
        outbox: Outbox,
        received: Received,
        gone: Gone,
        exchange: Exchange,
    ) -> Self {
        let host_env = host_environment(ClientEnvironment::of_this_process());
        Self(Arc::new(Inner {
            this,
            load,
            outbox,
            received,
            gone,
            exchange,
            grants: watch::Sender::default(),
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

    /// A connection to linked machine `machine`'s daemon, on which this one
    /// is its client, as a linked machine, or why there is none now,
    /// including for one that said it is going away while its connection
    /// lasts. One that ended fails each request with
    /// [`ClientError::Closed`]; one another replaced lasts while the answer
    /// here is held, within a limit ([`PeerLink`]). The next call here
    /// answers the connection up by then, if any.
    pub(crate) fn link(&self, machine: &DaemonId) -> Result<PeerLink, LinkUnavailable> {
        let peers = self.peers();
        let Some(peer) = peers.by_id.get(machine) else {
            return Err(LinkUnavailable::NotLinked(machine.clone()));
        };
        match peer.conn.usable() {
            Ok(live) => Ok(live.link.clone()),
            Err(Down::Connecting) if peer.dial.is_none() => Err(LinkUnavailable::NotDialed {
                machine: peer.identity.name.clone(),
            }),
            Err(down) => Err(down.unavailable(peer.identity.name.clone())),
        }
    }

    /// The linked machine `machine` names: by its daemon's id, or by what
    /// this machine calls it. `None` while the supervisor keeps no such
    /// link.
    pub(crate) fn find(&self, machine: &str) -> Option<DaemonIdentity> {
        self.lookup(machine).ok().flatten()
    }

    /// [`Self::find`], telling apart a machine linked no more from one
    /// this daemon cannot know of yet, before it first read the links
    /// ([`LinkUnavailable::NotReadYet`]): one look, so a read between the
    /// two cannot pass for the other.
    pub(crate) fn lookup(&self, machine: &str) -> Result<Option<DaemonIdentity>, LinkUnavailable> {
        self.peers().lookup(machine)
    }

    /// Whether this daemon has read its links, before which it keeps none.
    pub(crate) fn read(&self) -> Result<(), LinkUnavailable> {
        self.peers().read()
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
        let Ok(link) = self.link(machine) else {
            return false;
        };
        tell::<MeshUnlinked>(&link.client, &MeshUnlinkedParams::default())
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
                live.signals.close.cancel();
            }
        }
    }

    /// Takes a reverse channel to `peer`, which dialed this machine. `peer`
    /// must come from the token its `/peer` connection signed in with, never
    /// from anything it sent, or a linked machine could pose as another:
    /// what opened the channel vouches for it, a bridge with the daemon's
    /// key (`daemon::reverse::sort`), or the daemon's own listener with the
    /// pipe it asks for (`daemon::Pipes::open_reverse`). Once `peer`'s
    /// daemon answers on it as `peer`, it is this daemon's connection to
    /// `peer`, unless one opened by a lower daemon id is up and not given
    /// up.
    pub(crate) fn accept_reverse(&self, peer: DaemonIdentity, stream: ReverseStream) {
        let reached = Instant::now();
        let links = self.clone();
        tokio::spawn(async move {
            if let Err(why) = links.reverse(&peer, stream, reached).await {
                tracing::info!(machine = %peer.name, daemon = %peer.id, %why, "refused a linked machine's connection");
            }
        });
    }

    async fn reverse(
        &self,
        peer: &DaemonIdentity,
        stream: ReverseStream,
        reached: Instant,
    ) -> Result<(), String> {
        if !self.is_linked(&peer.id) {
            // The bridge may have finished the link since the last read.
            self.reload().await.map_err(|error| format!("{error:#}"))?;
            if !self.is_linked(&peer.id) {
                return Err("it is not linked with this machine".to_owned());
            }
        }
        let opened = dial::accept(stream, peer, reached, self.0.budget)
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
        let loaded = tokio::task::spawn_blocking(move || load()).await??;
        self.reconcile(&loaded, number);
        Ok(())
    }

    /// Keeps up the finished links `loaded` holds, read of the store as its
    /// `number`th read, and no other: dials each new one this machine knows
    /// a bridge of, and forgets each no longer kept, closing its
    /// connection. A read older than the last kept changes nothing.
    fn reconcile(&self, loaded: &Loaded, number: u64) {
        let Loaded {
            links,
            vouches_accepted,
        } = loaded;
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
            let report = Report {
                grant: link.may_here.clone(),
                vouch_accepted: vouch::admits(*vouches_accepted, &link.may_here).is_ok(),
            };
            let peer = peers
                .by_id
                .entry(id.clone())
                .or_insert_with(|| Peer::new(identity.clone(), report.clone()));
            peer.identity = identity;
            peer.report.send_if_modified(|reported| {
                let changed = *reported != report;
                if changed {
                    *reported = report;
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
        self.0.note_grants(links);
        let linked = owed_notices(&peers);
        self.0.received.keep_only(&linked);
        self.0.outbox.keep_only(linked, unix_now());
        let link_ids = links
            .kept()
            .map(|link| (link.peer.id.clone(), link.link_id()))
            .collect();
        self.0.outbox.drop_taken_back(&link_ids);
        drop(peers);
        for identity in gone {
            (self.0.gone)(identity, Unlinker::ThisMachine);
        }
    }

    /// Dials linked machine `id` at `url` with `token` whenever the two
    /// keep no connection, or one the other gave up, backing off between
    /// failures: a dial after which the two kept a connection for less than
    /// [`MIN_HELD`] counts as one.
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
    /// link, unless one opened by a lower daemon id is up by then and not
    /// given up.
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
    /// ([`replaces`]), which one the other daemon gave up never does. The
    /// one not kept lasts until neither daemon uses it ([`outlive`]), but
    /// one its own dialer replaced, having taken it for dead, ends at once.
    /// The machine still shows stopped if its goodbye holds for `opened`
    /// too ([`Away::holds_for`]). Of two of which it holds for one, the other
    /// is kept, whoever dialed, as that reaches a daemon started since.
    fn install(&self, id: &DaemonId, opened: Opened) {
        let Opened {
            client,
            notifications,
            opened_by,
            dialer,
            pid,
            reached,
            mut halves,
            close,
        } = opened;
        let client = Arc::new(client);
        let routes = Arc::new(SessionRoutes::default());
        let live_id = self.0.next_live.fetch_add(1, Ordering::Relaxed);
        let (link, uses) = PeerLink::new(Arc::clone(&client), Arc::clone(&routes));
        let mut upkeep = JoinSet::new();
        let (signals, machine) = {
            let mut peers = self.peers();
            let Some(peer) = peers.by_id.get_mut(id) else {
                return;
            };
            let machine = peer.identity.name.clone();
            let signals = Signals {
                close,
                replaced: CancellationToken::new(),
                forgotten: peer.forgotten.clone(),
                stop: self.0.stop.clone(),
            };
            let away = peer.goodbye.filter(|away| away.holds_for(pid, reached));
            if let Conn::Live(existing) = &peer.conn {
                let stopping = existing.away.is_some_and(|away| away.is_stopping());
                let stays = match (stopping, away.is_some()) {
                    // The other reaches a daemon started since, which may have
                    // this one as the link: closed, so it dials again.
                    (false, true) => {
                        signals.close.cancel();
                        true
                    }
                    (true, false) => false,
                    _ => !existing.given_up && !replaces(&dialer, &existing.dialer),
                };
                if stays {
                    tracing::debug!(%machine, "gave up a second connection to a linked machine, keeping the one up already");
                    drop(link);
                    // The other daemon may have it as the link still.
                    tokio::spawn(async move { outlive(halves, uses, &signals, &machine).await });
                    return;
                }
                if dialer == existing.dialer && !existing.given_up {
                    existing.signals.close.cancel();
                } else {
                    existing.signals.replaced.cancel();
                }
            }
            let now = unix_now();
            if let Some(away) = away {
                tracing::info!(%machine, daemon = %id, ?opened_by, "a linked machine that is stopping had another connection open");
                self.check_away(id, live_id, away, &client, &signals);
            } else {
                tracing::info!(%machine, daemon = %id, ?opened_by, "linked machine online");
            }
            upkeep.spawn(report_grants(Arc::clone(&client), peer.report.subscribe()));
            upkeep.spawn({
                let (outbox, id) = (self.0.outbox.clone(), id.clone());
                let client = Arc::clone(&client);
                async move { outbox.drain(id, client).await }
            });
            upkeep.spawn(self.0.exchange(&peer.identity, &client));
            peer.set(Conn::Live(Live {
                id: live_id,
                link,
                opened_by,
                dialer,
                pid,
                since: now,
                rtt_ms: None,
                away,
                given_up: false,
                signals: signals.clone(),
            }));
            peer.last_seen = Some(now);
            (signals, machine)
        };
        self.0.read_paths.notify_one();
        halves.asking.spawn(routes.serve(notifications));
        upkeep.spawn({
            let (links, id) = (self.clone(), id.clone());
            async move { links.ping(&id, live_id, &client).await }
        });
        let links = self.clone();
        let id = id.clone();
        tokio::spawn(async move {
            let stopped = carry(&mut halves, upkeep, &signals, || {
                links.given_up(&id, live_id);
            })
            .await;
            match stopped {
                Stopped::Ended => {
                    drop(halves);
                    links.ended(&id, live_id);
                }
                Stopped::GivenUp => {
                    links.ended(&id, live_id);
                    outlive(halves, uses, &signals, &machine).await;
                }
                Stopped::Replaced => outlive(halves, uses, &signals, &machine).await,
            }
            // Ends what waits on it still, as `check_gone` does.
            signals.close.cancel();
        });
    }

    /// Notes that the other daemon stopped asking on connection `live_id` to
    /// `id`, unless another replaced it: it asks on another, or dials again.
    /// Any connection replaces this one from now on, and this machine dials
    /// too, should the other not reach it.
    fn given_up(&self, id: &DaemonId, live_id: u64) {
        let mut peers = self.peers();
        let Some(peer) = peers.by_id.get_mut(id) else {
            return;
        };
        if let Conn::Live(live) = &mut peer.conn {
            if live.id == live_id {
                live.given_up = true;
                peer.up.send_replace(false);
            }
        }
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
        self.0.outbox.keep_only(owed_notices(&peers), now);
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
    /// Linked machine `identity`, told `report` of what it may do here,
    /// connecting.
    fn new(identity: DaemonIdentity, report: Report) -> Self {
        Self {
            identity,
            dial: None,
            dialing: None,
            conn: Conn::Down(Down::Connecting),
            goodbye: None,
            last_seen: None,
            path: None,
            up: watch::Sender::new(false),
            report: watch::Sender::new(report),
            forgotten: CancellationToken::new(),
        }
    }

    /// Sets whether the two are connected, waking a dial loop waiting on
    /// it.
    fn set(&mut self, conn: Conn) {
        self.up.send_replace(matches!(conn, Conn::Live(_)));
        self.conn = conn;
    }

    /// Stops dialing it and closes its connections, as it is no longer
    /// linked.
    fn forget(&self) {
        if let Some(dialing) = &self.dialing {
            dialing.abort();
        }
        self.forgotten.cancel();
    }
}

mod away;
mod connection;
mod down;
mod exchange;
mod paths;
mod tell;
mod unavailable;

pub(crate) use unavailable::LinkUnavailable;

#[cfg(test)]
#[path = "supervisor_tests.rs"]
mod tests;
