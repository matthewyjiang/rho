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
//!   (`daemon_http::peer`).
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
//!   ([`rho_protocol::methods::MESH_GRANT_REPORT`]), so a grant changed
//!   while the two were apart shows on the other side.
//!
//! The links are read from their store every [`STORE_POLL`], as the bridge
//! finishes a link in its own process, and at once when this daemon changes
//! them ([`Links::refresh`]).

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

use rho_protocol::{
    methods::{MeshGrantReport, MeshPing},
    BridgeUrl, Client, ClientEnvironment, ClientError, ClientHello, ClientInfo, DaemonId,
    DaemonIdentity, LinkGrant, LinkOpener, LinkState, MeshGrantReportParams, MeshPingParams,
    Notifications,
};
use rho_sdk::CancellationToken;
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{watch, Notify},
    task::{AbortHandle, JoinSet},
};

use super::{
    identity::ThisMachine,
    store::{DialToken, LinkSet},
};
use crate::{
    app::{
        daemon_http::peer::{self, DialFailed, Endpoint},
        pull_requests::unix_ms,
    },
    daemon::{reverse::Sorted, DaemonPaths, RawStream},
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

/// The longest a new connection's handshake waits for the far daemon.
//
// As long as a dial's step waits (`daemon_http::peer::DIAL_TIMEOUT`): a
// daemon answers a hello within milliseconds, plus a relayed round trip.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// The longest this machine waits for a linked machine to answer what it
/// tells it about the link: an unlink, or a grant.
//
// A person waits on an unlink. The far daemon answers from its link store,
// within a millisecond (`STORE_POLL`), plus a relayed NetBird round trip of
// a few hundred; past 10 s the link is as good as down, and the other side
// learns when it next reaches this one.
pub(crate) const TELL_TIMEOUT: Duration = Duration::from_secs(10);

/// The buffer between a link's `/ws` relay and the client that reads it.
//
// Backpressure, not buffering, as the bridge's binary frames are
// (`daemon_http::bridge::STREAM_FRAME_BYTES`, 64 KiB).
const DUPLEX_BYTES: usize = 64 * 1024;

/// Reads the links from the store they are kept in. Blocking.
pub(crate) type LoadLinks = Arc<dyn Fn() -> anyhow::Result<LinkSet> + Send + Sync>;

/// The links this daemon keeps up. Cloning shares them.
#[derive(Clone)]
pub(crate) struct Links(Arc<Inner>);

struct Inner {
    this: ThisMachine,
    load: LoadLinks,
    /// What a linked machine's sessions here get as their environment, as
    /// the bridge gives a linked machine its own: this process's.
    host_env: Map<String, Value>,
    peers: Mutex<HashMap<DaemonId, Peer>>,
    refresh: Notify,
    stop: CancellationToken,
    next_live: AtomicU64,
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
    live: Option<Live>,
    /// How it is, while no connection is live.
    down: Down,
    /// Unix seconds when it last answered.
    last_seen: Option<u64>,
    /// Whether a connection is live, which a dial loop waits on.
    up: watch::Sender<bool>,
}

/// How a linked machine is while the two keep no connection.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Down {
    /// No dial has ended yet.
    Connecting,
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
    opened_by: LinkOpener,
    /// The daemon that dialed: this one or the peer.
    dialer: DaemonId,
    since: u64,
    rtt_ms: Option<u64>,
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
}

/// Why [`Links::client`] has no connection to a machine now. Each names the
/// machine as this one calls it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum LinkUnavailable {
    #[error("no machine linked with this one has the id {0}")]
    NotLinked(DaemonId),
    #[error("{machine} is not connected yet; try again in a moment")]
    Connecting { machine: String },
    #[error("{machine} is unreachable (link down since {})", moment(*.since))]
    Unreachable { machine: String, since: u64 },
    #[error("{machine} runs rho {version}, which can't keep a link with this machine; update rho on {machine}")]
    NeedsUpdate { machine: String, version: String },
    #[error("{machine} unlinked this machine (refused since {})", moment(*.since))]
    Unlinked { machine: String, since: u64 },
}

/// Unix seconds `since`, for a person.
fn moment(since: u64) -> String {
    let at = std::time::UNIX_EPOCH + Duration::from_secs(since);
    humantime::format_rfc3339_seconds(at).to_string()
}

fn unix_now() -> u64 {
    unix_ms() / 1000
}

/// What every connection a link opens says it is.
fn hello() -> ClientHello {
    ClientHello::agent(ClientInfo {
        name: "rho-daemon".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
    })
}

impl Links {
    /// The links of the daemon `this`, read with `load`, none of them kept
    /// up before [`Self::keep_up`] runs.
    pub(crate) fn new(this: ThisMachine, load: LoadLinks) -> Self {
        let host_env = ClientEnvironment::of_this_process()
            .into_iter()
            .map(|(name, value)| (name, Value::String(value)))
            .collect();
        Self(Arc::new(Inner {
            this,
            load,
            host_env,
            peers: Mutex::new(HashMap::new()),
            refresh: Notify::new(),
            stop: CancellationToken::new(),
            next_live: AtomicU64::new(1),
        }))
    }

    /// Keeps every link up until [`Self::stop`]: reads the links every
    /// [`STORE_POLL`] and on [`Self::refresh`], dialing the new ones and
    /// closing those no longer kept.
    pub(crate) async fn keep_up(&self) {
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
        self.0.stop.cancel();
        for (_, peer) in self.peers().drain() {
            peer.forget();
        }
    }

    /// A client connected to linked machine `machine`'s daemon, as a linked
    /// machine, or why there is none now. It holds while the connection
    /// lasts; one that ended fails each request with
    /// [`ClientError::Closed`], and the next call here answers the
    /// connection that replaced it, if any.
    pub(crate) fn client(&self, machine: &DaemonId) -> Result<Arc<Client>, LinkUnavailable> {
        let peers = self.peers();
        let Some(peer) = peers.get(machine) else {
            return Err(LinkUnavailable::NotLinked(machine.clone()));
        };
        if let Some(live) = &peer.live {
            return Ok(Arc::clone(&live.client));
        }
        let name = peer.identity.name.clone();
        Err(match peer.down.clone() {
            Down::Connecting => LinkUnavailable::Connecting { machine: name },
            Down::Unreachable { since } => LinkUnavailable::Unreachable {
                machine: name,
                since,
            },
            Down::NeedsUpdate { version } => LinkUnavailable::NeedsUpdate {
                machine: name,
                version,
            },
            Down::Unlinked { since } => LinkUnavailable::Unlinked {
                machine: name,
                since,
            },
        })
    }

    /// Whether linked machine `machine` and this one are connected now:
    /// connecting while the supervisor has not read its link yet.
    pub(crate) fn view(&self, machine: &DaemonId) -> LinkView {
        let peers = self.peers();
        let Some(peer) = peers.get(machine) else {
            return LinkView {
                state: LinkState::Connecting,
                opened_by: None,
                last_seen: None,
            };
        };
        let (state, opened_by) = match &peer.live {
            Some(live) => (
                LinkState::Online {
                    since: live.since,
                    rtt_ms: live.rtt_ms,
                },
                Some(live.opened_by),
            ),
            None => (
                match peer.down.clone() {
                    Down::Connecting => LinkState::Connecting,
                    Down::Unreachable { since } => LinkState::Unreachable { since },
                    Down::NeedsUpdate { version } => LinkState::NeedsUpdate { version },
                    Down::Unlinked { since } => LinkState::Unlinked { since },
                },
                None,
            ),
        };
        LinkView {
            state,
            opened_by,
            last_seen: peer.last_seen,
        }
    }

    /// Takes a reverse channel this machine's bridge opened for `peer`,
    /// which dialed it: once `peer`'s daemon answers on it as `peer`, it is
    /// this daemon's connection to `peer`, unless one opened by a lower
    /// daemon id is up.
    pub(crate) fn accept_reverse(&self, peer: DaemonIdentity, stream: Sorted<RawStream>) {
        let links = self.clone();
        tokio::spawn(async move {
            if let Err(why) = links.reverse(&peer, stream).await {
                tracing::info!(machine = %peer.name, daemon = %peer.id, %why, "refused a linked machine's connection");
            }
        });
    }

    async fn reverse(
        &self,
        peer: &DaemonIdentity,
        stream: Sorted<RawStream>,
    ) -> Result<(), String> {
        if !self.is_linked(&peer.id) {
            // The bridge may have finished the link since the last read.
            self.reload().await.map_err(|error| format!("{error:#}"))?;
            if !self.is_linked(&peer.id) {
                return Err("it is not linked with this machine".to_owned());
            }
        }
        let mut parts = JoinSet::new();
        let (client, notifications) = handshake(stream, &peer.id, &mut parts)
            .await
            .map_err(|failed| format!("{failed:?}"))?;
        self.install(
            &peer.id,
            Opened {
                client,
                notifications,
                opened_by: LinkOpener::Peer,
                dialer: peer.id.clone(),
                parts,
                close: CancellationToken::new(),
            },
        );
        Ok(())
    }

    fn peers(&self) -> MutexGuard<'_, HashMap<DaemonId, Peer>> {
        self.0.peers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_linked(&self, machine: &DaemonId) -> bool {
        self.peers().contains_key(machine)
    }

    async fn reload(&self) -> anyhow::Result<()> {
        let load = Arc::clone(&self.0.load);
        let links = tokio::task::spawn_blocking(move || load()).await??;
        if !self.0.stop.is_cancelled() {
            self.reconcile(&links);
        }
        Ok(())
    }

    /// Keeps up the finished links in `links` and no other: dials each
    /// new one this machine knows a bridge of, and forgets each no longer
    /// kept, closing its connection.
    fn reconcile(&self, links: &LinkSet) {
        let now = unix_now();
        let mut peers = self.peers();
        let kept: HashMap<&DaemonId, _> = links.kept().map(|link| (&link.peer.id, link)).collect();
        peers.retain(|id, peer| {
            let keep = kept.contains_key(id);
            if !keep {
                peer.forget();
            }
            keep
        });
        for (id, link) in kept {
            let identity = DaemonIdentity::new(id.clone(), link.name.clone());
            let dial = link.url.clone().zip(link.dial_token().cloned());
            let peer = peers
                .entry(id.clone())
                .or_insert_with(|| Peer::new(identity.clone(), dial.is_some(), now));
            peer.identity = identity;
            if peer.dial != dial {
                if let Some(dialing) = peer.dialing.take() {
                    dialing.abort();
                }
                peer.dialing = dial.clone().map(|(url, token)| {
                    let links = self.clone();
                    let id = id.clone();
                    tokio::spawn(async move { links.dial_loop(id, url, token).await })
                        .abort_handle()
                });
                peer.dial = dial;
            }
        }
    }

    /// Dials linked machine `id` at `url` with `token` whenever the two
    /// keep no connection, backing off between failures.
    async fn dial_loop(self, id: DaemonId, url: String, token: DialToken) {
        let Some(mut up) = self.peers().get(&id).map(|peer| peer.up.subscribe()) else {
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
            let wait = match self.dial(&id, &url, &token).await {
                Ok(()) => {
                    backoff = MIN_BACKOFF;
                    MIN_BACKOFF
                }
                Err(failed) => {
                    self.note_down(&id, failed);
                    let wait = backoff;
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                    wait
                }
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// Dials linked machine `id` once: checks its bridge serves it, opens
    /// its `/ws` and its `/peer`, and keeps the two as the link, unless one
    /// opened by a lower daemon id is up by then.
    async fn dial(
        &self,
        id: &DaemonId,
        url: &BridgeUrl,
        token: &DialToken,
    ) -> Result<(), DialFailed> {
        let Some(identity) = self.peers().get(id).map(|peer| peer.identity.clone()) else {
            return Ok(());
        };
        let version = peer::check_machine(url, id).await?;
        let outdated = |failed: DialFailed| match failed {
            DialFailed::Outdated { version: None } => DialFailed::Outdated {
                version: Some(version.clone()),
            },
            failed => failed,
        };
        let close = CancellationToken::new();
        let mut parts = JoinSet::new();
        let ws = peer::dial(url, Endpoint::Client, token.secret())
            .await
            .map_err(outdated)?;
        let (local, remote) = tokio::io::duplex(DUPLEX_BYTES);
        parts.spawn({
            let (identity, close) = (identity.clone(), close.clone());
            async move { peer::carry_client(ws, remote, &identity, close.cancelled()).await }
        });
        let (client, notifications) = handshake(local, id, &mut parts).await.map_err(outdated)?;
        let reverse = peer::dial(url, Endpoint::Reverse, token.secret())
            .await
            .map_err(outdated)?;
        let paths = DaemonPaths::of_this_process()
            .map_err(|error| DialFailed::Unreachable(format!("{error:#}")))?;
        let daemon = crate::daemon::connect_raw(&paths).await.map_err(|error| {
            DialFailed::Unreachable(format!("could not reach this daemon: {error}"))
        })?;
        parts.spawn({
            let (links, identity, close) = (self.clone(), identity.clone(), close.clone());
            async move {
                peer::serve_reverse(
                    reverse,
                    daemon,
                    &identity,
                    &links.0.host_env,
                    close.cancelled(),
                )
                .await;
            }
        });
        self.install(
            id,
            Opened {
                client,
                notifications,
                opened_by: LinkOpener::ThisMachine,
                dialer: self.0.this.identity().id,
                parts,
                close,
            },
        );
        Ok(())
    }

    /// Keeps `opened` as the connection to `id`, unless one whose dialer
    /// has a lower daemon id is up, which then stays and `opened` is
    /// closed. Of two opened by the same daemon, the newer is kept: that
    /// daemon dials only once it took the older for dead.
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
        let live_id = self.0.next_live.fetch_add(1, Ordering::Relaxed);
        {
            let mut peers = self.peers();
            let Some(peer) = peers.get_mut(id) else {
                return;
            };
            if let Some(existing) = &peer.live {
                if dialer > existing.dialer {
                    tracing::debug!(machine = %peer.identity.name, "closed a second connection to a linked machine, keeping the one the lower id opened");
                    return;
                }
                existing.close.cancel();
            }
            let now = unix_now();
            tracing::info!(machine = %peer.identity.name, daemon = %id, ?opened_by, "linked machine online");
            peer.live = Some(Live {
                id: live_id,
                client: Arc::clone(&client),
                opened_by,
                dialer,
                since: now,
                rtt_ms: None,
                close: close.clone(),
            });
            peer.last_seen = Some(now);
            peer.up.send_replace(true);
        }
        parts.spawn(drain(notifications));
        parts.spawn({
            let (links, id, client) = (self.clone(), id.clone(), Arc::clone(&client));
            async move { links.ping(&id, live_id, &client).await }
        });
        tokio::spawn({
            let (links, id) = (self.clone(), id.clone());
            async move { links.report_grant(&id, &client).await }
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
        let Some(peer) = peers.get_mut(id) else {
            return;
        };
        if peer.live.as_ref().is_none_or(|live| live.id != live_id) {
            return;
        }
        peer.live = None;
        peer.down = Down::Unreachable { since: unix_now() };
        peer.up.send_replace(false);
        tracing::info!(machine = %peer.identity.name, daemon = %id, "linked machine offline");
    }

    /// Notes why a dial to `id` reached no link, keeping when it went
    /// quiet, logging each change.
    fn note_down(&self, id: &DaemonId, failed: DialFailed) {
        let now = unix_now();
        let mut peers = self.peers();
        let Some(peer) = peers.get_mut(id) else {
            return;
        };
        let (down, why) = match failed {
            DialFailed::Unreachable(why) => (
                match peer.down {
                    Down::Unreachable { since } => Down::Unreachable { since },
                    _ => Down::Unreachable { since: now },
                },
                why,
            ),
            DialFailed::Refused => (
                match peer.down {
                    Down::Unlinked { since } => Down::Unlinked { since },
                    _ => Down::Unlinked { since: now },
                },
                "its bridge refused this machine's token".to_owned(),
            ),
            DialFailed::Outdated { version } => {
                let version = version.unwrap_or_else(|| "from before rho kept links up".to_owned());
                let why = format!("its rho ({version}) can't keep a link");
                (Down::NeedsUpdate { version }, why)
            }
        };
        if std::mem::discriminant(&down) == std::mem::discriminant(&peer.down) {
            tracing::debug!(machine = %peer.identity.name, daemon = %id, %why, "could not reach a linked machine");
        } else {
            tracing::debug!(machine = %peer.identity.name, daemon = %id, %why, "could not reach a linked machine");
        }
        peer.down = down;
    }

    /// Pings `client`, connection `live_id` to `id`, every
    /// [`PING_INTERVAL`], first at once, keeping the round trip; returns
    /// once one goes unanswered for [`PING_TIMEOUT`] or the connection
    /// fails. Any answer counts, as a daemon that doesn't know the ping
    /// still answers it.
    async fn ping(&self, id: &DaemonId, live_id: u64, client: &Client) {
        loop {
            let sent = Instant::now();
            let answered = tokio::time::timeout(
                PING_TIMEOUT,
                client.request::<MeshPing>(&MeshPingParams::default()),
            )
            .await;
            match answered {
                Ok(Ok(_) | Err(ClientError::Rpc { .. })) => {}
                Ok(Err(_)) | Err(_) => return,
            }
            let rtt_ms = u64::try_from(sent.elapsed().as_millis()).unwrap_or(u64::MAX);
            if let Some(peer) = self.peers().get_mut(id) {
                peer.last_seen = Some(unix_now());
                if let Some(live) = peer.live.as_mut().filter(|live| live.id == live_id) {
                    live.rtt_ms = Some(rtt_ms);
                }
            }
            tokio::time::sleep(PING_INTERVAL).await;
        }
    }

    /// Reports to linked machine `id`, over `client`, what this machine
    /// lets it do here, best effort: a link brought up reports it, as a
    /// grant changed while the two were apart reached no one.
    async fn report_grant(&self, id: &DaemonId, client: &Client) {
        let load = Arc::clone(&self.0.load);
        let grant = match tokio::task::spawn_blocking(move || load()).await {
            Ok(Ok(links)) => match links.find(id.as_str()) {
                Ok(link) => link.may_here.clone(),
                Err(_) => return,
            },
            Ok(Err(error)) => {
                tracing::debug!(error = %format!("{error:#}"), "could not read a grant to report it");
                return;
            }
            Err(_) => return,
        };
        report(client, &grant).await;
    }
}

/// Reports `grant` over `client`, a linked machine's, waiting at most
/// [`TELL_TIMEOUT`]; whether the far side took it.
pub(crate) async fn report(client: &Client, grant: &LinkGrant) -> bool {
    let reported = tokio::time::timeout(
        TELL_TIMEOUT,
        client.request::<MeshGrantReport>(&MeshGrantReportParams::new(grant)),
    )
    .await;
    match reported {
        Ok(Ok(_)) => true,
        Ok(Err(error)) => {
            tracing::debug!(%error, "a linked machine did not take a grant report");
            false
        }
        Err(_) => false,
    }
}

/// A connection just opened to a linked machine, with what keeps it.
struct Opened {
    client: Client,
    notifications: Notifications,
    opened_by: LinkOpener,
    dialer: DaemonId,
    /// The tasks it runs on: its I/O and relays. The first to end ends it.
    parts: JoinSet<()>,
    /// Ends the relays gracefully.
    close: CancellationToken,
}

/// Handshakes on `stream` with linked machine `expected`'s daemon, running
/// its I/O in `parts`: the client and its notifications once the daemon
/// answered as `expected`.
async fn handshake<S>(
    stream: S,
    expected: &DaemonId,
    parts: &mut JoinSet<()>,
) -> Result<(Client, Notifications), DialFailed>
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (handshake, io) = Client::handshake_with_io(stream, hello());
    parts.spawn(io);
    let handshaken = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await;
    let (client, notifications, answered) = match handshaken {
        Ok(Ok(handshaken)) => handshaken,
        Ok(Err(ClientError::VersionMismatch(_) | ClientError::UnreadableHello(_))) => {
            return Err(DialFailed::Outdated { version: None })
        }
        Ok(Err(error)) => {
            return Err(DialFailed::Unreachable(format!(
                "its daemon refused the connection: {error}"
            )))
        }
        Err(_) => {
            return Err(DialFailed::Unreachable(format!(
                "its daemon did not answer within HANDSHAKE_TIMEOUT ({HANDSHAKE_TIMEOUT:?})"
            )))
        }
    };
    match client.daemon_identity() {
        Some(identity) if identity.id == *expected => Ok((client, notifications)),
        Some(identity) => Err(DialFailed::Unreachable(format!(
            "its daemon answered as another machine ({})",
            identity.id
        ))),
        None => Err(DialFailed::Outdated {
            version: Some(answered.daemon.version),
        }),
    }
}

/// Reads a connection's notifications until it ends: nothing here asks for
/// any yet.
async fn drain(mut notifications: Notifications) {
    while notifications.recv().await.is_some() {}
}

impl Peer {
    fn new(identity: DaemonIdentity, dials: bool, now: u64) -> Self {
        Self {
            identity,
            dial: None,
            dialing: None,
            live: None,
            down: if dials {
                Down::Connecting
            } else {
                Down::Unreachable { since: now }
            },
            last_seen: None,
            up: watch::Sender::new(false),
        }
    }

    /// Stops dialing it and closes its connection, as it is no longer
    /// linked.
    fn forget(&self) {
        if let Some(dialing) = &self.dialing {
            dialing.abort();
        }
        if let Some(live) = &self.live {
            live.close.cancel();
        }
    }
}
