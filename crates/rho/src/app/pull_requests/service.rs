//! The daemon's PR service, [`PullRequests`]: every session's record, the
//! snapshot of each pull request read (shared by all sessions that link
//! it), what clients look at and the branch lookups that serves, the forges
//! behind their read lock, and the channel that asks the daemon to wake
//! sessions with news.
//!
//! Locks, each taken before the next and never after it:
//! - `lines`, held only to join a host's line or take what waits there (see
//!   [`super::line`]). Each host's one task keeps what a batch learned in
//!   `state` before it starts the next, so a read that started later is
//!   never overwritten by an older one;
//! - a session's feed lock in the daemon, under which its reporter reads
//!   the session's view; nothing takes a feed lock while holding `state`;
//! - `state`, a plain mutex, never held across an await, and held while a
//!   record is saved so saves of one session never reorder;
//! - `budgets`, held only to read or keep one host's budget.
//!
//! Every change to what a session's view shows goes through
//! [`Shared::update`], which tells the daemon's reporter once `state` is
//! released.

use std::{
    collections::HashMap,
    fmt,
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

use futures_util::{stream::FuturesUnordered, StreamExt as _};
use rho_sdk::SessionId;
use tokio::sync::{mpsc, Notify};

use super::{
    checkout::{Checkout, Looked},
    due::{self, ShowOf},
    gh::ReadError,
    inbox::{refusal, PullRequestError, PullRequestInbox},
    interest::{Cadence, Interest, Lease, Shown},
    line::Lines,
    model::{BranchId, Found, Head, PrDetail, PrId, PrSummary, RepoId},
    poller::Budgets,
    record::{SessionRecord, Stood},
    registry::ForgeRegistry,
    state::News,
    store::PullRequestStore,
    wire,
};

/// The daemon-wide PR service. Cheap to clone; every clone is the same
/// service.
#[derive(Clone)]
pub(crate) struct PullRequests(Arc<Shared>);

/// What [`PullRequests`] and each [`PullRequestInbox`] share.
pub(super) struct Shared {
    /// The record files, or why they could not be opened: then every tool
    /// operation fails with that cause.
    store: Result<PullRequestStore, String>,
    /// Never held for the disk.
    state: Mutex<State>,
    /// How the pull requests of each session with any stand, as the last
    /// [`Self::update`] left them, so no list of sessions waits for a poll.
    standings: Mutex<Arc<HashMap<SessionId, Standing>>>,
    /// Only a host's task reads through them ([`super::reader::Reader`]);
    /// the rest ask which hosts they serve.
    pub(super) forges: Arc<ForgeRegistry>,
    pub(super) lines: Lines,
    /// Each host's budget as its task last kept it, readable without
    /// waiting on a read in flight.
    pub(super) budgets: Arc<Budgets>,
    /// Told after every [`Self::update`]: a session's view may differ.
    changed: Arc<Notify>,
    /// Wakes the poll loop before its period ends; see [`Self::leased`]
    /// and [`Self::poke_if_leased`].
    poke: Notify,
    wakes: mpsc::UnboundedSender<SessionId>,
    wake_requests: Mutex<Option<mpsc::UnboundedReceiver<SessionId>>>,
}

/// How the linked pull requests a session's work waits on stand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Standing {
    /// See [`SessionRecord::all_merged_at`].
    pub(crate) all_merged_at: Option<u64>,
    /// See [`SessionRecord::last_forge_merged_at`].
    pub(crate) last_forge_merged_at: Option<u64>,
    /// Whether one is left unmerged.
    pub(crate) unmerged: bool,
}

impl Standing {
    fn of_each(sessions: &HashMap<SessionId, Entry>) -> Arc<HashMap<SessionId, Self>> {
        let linked = sessions
            .iter()
            .filter(|(_, entry)| !entry.record.links().is_empty());
        let each = linked.map(|(session, Entry { record, .. })| {
            let standing = Self {
                all_merged_at: record.all_merged_at(),
                last_forge_merged_at: record.last_forge_merged_at(),
                unmerged: !record.none_unmerged(),
            };
            (session.clone(), standing)
        });
        Arc::new(each.collect())
    }
}

/// A session a tick queued news for.
pub(super) struct Told {
    pub(super) session: SessionId,
    /// The session's [`Entry::notify`].
    pub(super) notify: Arc<Notify>,
}

/// What the service holds in memory.
#[derive(Default)]
pub(super) struct State {
    pub(super) sessions: HashMap<SessionId, Entry>,
    /// What the last reads found of each pull request a session links or
    /// a branch lookup found.
    pub(super) snapshots: HashMap<PrId, Snapshot>,
    /// What clients look at.
    pub(super) interest: Interest,
    /// What the last lookup of each branch a session has checked out found.
    pub(super) branches: HashMap<BranchId, BranchRead>,
    /// Each repository's default branch, which has no PR of its own, as
    /// the last read in it said.
    pub(super) default_branches: HashMap<RepoId, DefaultBranch>,
}

/// A repository's default branch as one read saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DefaultBranch {
    /// `None` when the repository has none.
    pub(super) name: Option<String>,
    /// When the read saw it, in unix milliseconds.
    pub(super) at: u64,
}

impl State {
    /// `session`'s entry, made empty when it has none.
    pub(super) fn entry(&mut self, session: &SessionId) -> &mut Entry {
        self.sessions
            .entry(session.clone())
            .or_insert_with(|| Entry::new(SessionRecord::default()))
    }

    /// The PR the last lookup of `branch` found.
    pub(super) fn found(&self, branch: &BranchId) -> Option<&PrId> {
        match self.branches.get(branch)?.found.as_ref()? {
            Found::Pr(summary) => Some(&summary.id),
            Found::None | Found::OnlyForks(_) => None,
        }
    }

    /// The PR `checkout` shows: the one its lookup last found, or, while
    /// that finds none, the one [`Self::kept`] keeps.
    pub(super) fn found_for(&self, checkout: &Checkout) -> Option<&PrId> {
        let branch = checkout.branch()?;
        self.found(branch)
            .or_else(|| self.found(self.kept(checkout)?))
    }

    /// The lookup whose PR `checkout` keeps while its own finds none: of
    /// the commits below HEAD it builds on ([`Checkout::builds_on`]), the
    /// nearest one whose lookup, in the same repository, found a PR. After
    /// another local commit, the review cut from the one before stays the
    /// checkout's while HEAD still builds on it, until a lookup of HEAD
    /// finds one.
    pub(super) fn kept(&self, checkout: &Checkout) -> Option<&BranchId> {
        let repo = &checkout.branch()?.repo;
        let below = checkout.builds_on();
        self.branches
            .iter()
            .filter(|(kept, read)| kept.repo == *repo && matches!(read.found, Some(Found::Pr(_))))
            .filter_map(|(kept, _)| {
                let oid = kept.head.oid()?;
                let at = below.iter().position(|below| below == oid)?;
                Some((at, kept))
            })
            .min_by_key(|(at, _)| *at)
            .map(|(_, kept)| kept)
    }

    /// Makes `session`'s branch lookup due again when `pr`, just linked or
    /// watched, is in its repository (or in those its workspace holds, each
    /// branch of it) and no last lookup there found it:
    /// it may be the PR the session's agent has just opened for its branch.
    /// Otherwise clients would show it beside a branch that says it has
    /// none until the lookup's next period.
    pub(super) fn recheck_branch(&mut self, session: &SessionId, pr: &PrId) {
        // Each checkout of its repository: a folder may hold two clones of it.
        let checkouts: Vec<(&BranchId, &Checkout)> = self
            .interest
            .session(session)
            .into_iter()
            .flat_map(|interest| interest.looked_up())
            .filter_map(|(_, checkout)| Some((checkout.branch()?, checkout)))
            .filter(|(branch, _)| branch.repo == pr.repo)
            .collect();
        let found = |checkout| self.found_for(checkout) == Some(pr);
        if checkouts.iter().any(|(_, checkout)| found(checkout)) {
            return;
        }
        let branches: Vec<BranchId> = checkouts
            .into_iter()
            .map(|(branch, _)| branch.clone())
            .collect();
        for branch in &branches {
            if let Some(read) = self.branches.get_mut(branch) {
                read.asked_at = None;
            }
        }
    }

    /// Whether `branch` is its repository's default branch, which has no
    /// PR of its own, as the last read in its repository said.
    pub(super) fn is_default(&self, branch: &BranchId) -> bool {
        self.default_seen_at(branch).is_some()
    }

    /// When the last read in `branch`'s repository saw it as the default
    /// branch, in unix milliseconds; `None` when it did not.
    pub(super) fn default_seen_at(&self, branch: &BranchId) -> Option<u64> {
        // A lookup by commit is asked even of the default branch, when it
        // has commits of its own.
        let Head::Branch(name) = &branch.head else {
            return None;
        };
        let default = self.default_branches.get(&branch.repo)?;
        (default.name.as_deref() == Some(name.as_str())).then_some(default.at)
    }

    /// Whether any session watches `pr`.
    pub(super) fn watched(&self, pr: &PrId) -> bool {
        self.sessions
            .values()
            .any(|entry| entry.record.watching().any(|(link, _)| link.pr == *pr))
    }
}

/// One session's side of [`State`].
pub(super) struct Entry {
    /// As saved, after every change.
    pub(super) record: SessionRecord,
    /// The seqs of news a turn took and has neither acknowledged nor put
    /// back: queued still, on disk too, and not offered again.
    pub(super) in_flight: Vec<u64>,
    /// Told when news arrives or is put back.
    pub(super) notify: Arc<Notify>,
}

impl Entry {
    pub(super) fn new(record: SessionRecord) -> Self {
        Self {
            record,
            in_flight: Vec::new(),
            notify: Arc::new(Notify::new()),
        }
    }

    /// Queued news no turn has taken, oldest first.
    pub(super) fn waiting(&self) -> impl Iterator<Item = &News> + '_ {
        self.record
            .news()
            .iter()
            .filter(|news| !self.in_flight.contains(&news.seq))
    }

    /// Un-marks the news `seqs` names as in flight.
    pub(super) fn release(&mut self, seqs: &[u64]) {
        self.in_flight.retain(|seq| !seqs.contains(seq));
    }

    /// Whether dropping it loses nothing: no links, never any news (so its
    /// [news generation](SessionRecord::news_generation) cannot go back),
    /// and no one waiting on its `notify`, whom a new entry would not tell.
    /// The sessions that only ever asked for news without watching.
    pub(super) fn disposable(&self) -> bool {
        self.record.is_empty()
            && self.record.news_generation() == 0
            && Arc::strong_count(&self.notify) == 1
    }
}

/// What rho last read of one pull request.
#[derive(Default)]
pub(super) struct Snapshot {
    /// The newest summary, from a summary or a detail.
    pub(super) summary: Option<PrSummary>,
    /// The last detail a tick read, against which its watches were
    /// evaluated, or one read before any session watched it. Kept while a
    /// session watches it or a client shows it.
    pub(super) detail: Option<Detailed>,
    /// A detail of a watched PR a client's show read outside a tick, which
    /// no watch has been evaluated against: it answers shows only, while
    /// it is as new as [`Self::detail`] or newer (see
    /// [`Self::newest_detail`]). See `Shared::keep_unjudged`.
    pub(super) unjudged: Option<Detailed>,
    /// When anything was last read of it, in unix milliseconds.
    pub(super) read_at: Option<u64>,
    /// When a tick last asked for it, or a read outside a tick of a PR no
    /// session watches, in unix milliseconds, whether or not the read
    /// succeeded: what its cadence counts from, so a failing read is not
    /// asked again on every tick.
    pub(super) asked_at: Option<u64>,
    /// When a read of it outside a tick last failed, in unix milliseconds:
    /// a cached show retries it only once the shown cadence allows since
    /// then (see [`due::show_reads`]). Kept apart from [`Self::asked_at`],
    /// which shows never move for a watched PR, so they cannot postpone
    /// its watch.
    pub(super) show_failed_at: Option<u64>,
    /// Why the last read failed; `None` once one succeeds.
    pub(super) trouble: Option<Trouble>,
}

/// What the last lookup of one branch found.
#[derive(Debug, Default)]
pub(super) struct BranchRead {
    /// `None` until a lookup succeeds.
    pub(super) found: Option<Found>,
    /// When it was last looked up, in unix milliseconds, whether or not the
    /// lookup succeeded.
    pub(super) asked_at: Option<u64>,
    /// Why the last lookup failed; `None` once one succeeds.
    pub(super) trouble: Option<Trouble>,
}

/// Why the last read of a pull request or branch failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// The forge answered without it: no such PR, or a repository the
    /// account can't see, in the forge's words.
    Refused(String),
    /// The read got no answer.
    Failed(ReadError),
}

impl fmt::Display for Trouble {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(why) => formatter.write_str(why),
            Self::Failed(error) => write!(formatter, "{error}"),
        }
    }
}

/// A full read and when it was taken, in unix milliseconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Detailed {
    pub(crate) detail: PrDetail,
    pub(crate) at: u64,
}

/// Whether a client's show reads the forge before it answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShowRead {
    /// Answer from the last read; the forge is read first only when there
    /// is no detail to answer with (see [`PullRequests::show`]).
    Cached,
    /// Read the forge now, as after the user's own action on the PR.
    Fresh,
}

/// What a client shows of a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShowTarget {
    /// The pull request of the branch its workspace has checked out.
    Branch,
    /// A pull request linked to it, as [`PullRequestInbox::resolve`]
    /// resolved the client's text.
    Linked(PrId),
    /// The pull request of the branch of the repository at this folder,
    /// one its workspace holds.
    Repo(PathBuf),
}

impl Snapshot {
    pub(super) fn viewer_unavailable(&self) -> bool {
        self.detail
            .as_ref()
            .is_some_and(|read| matches!(read.detail.viewer, super::model::Viewer::Unavailable))
    }

    pub(super) fn saw_summary(&mut self, summary: PrSummary, now: u64) {
        self.summary = Some(summary);
        self.read_at = Some(now);
        self.trouble = None;
    }

    pub(super) fn saw_detail(&mut self, detail: PrDetail, now: u64) {
        self.saw_summary(detail.summary.clone(), now);
        self.detail = Some(Detailed { detail, at: now });
        if self
            .unjudged
            .as_ref()
            .is_some_and(|unjudged| unjudged.at <= now)
        {
            self.unjudged = None;
        }
    }

    /// A show read `detail` of a watched PR at `now`, outside a tick: its
    /// summary is the newest, and its detail answers shows only.
    pub(super) fn saw_unjudged(&mut self, detail: PrDetail, now: u64) {
        self.saw_summary(detail.summary.clone(), now);
        self.unjudged = Some(Detailed { detail, at: now });
    }

    /// The newest detail kept. On equal times the unjudged one wins: a
    /// show stores it after the tick that read at the same time.
    pub(super) fn newest_detail(&self) -> Option<&Detailed> {
        match (&self.detail, &self.unjudged) {
            (Some(judged), Some(unjudged)) if unjudged.at >= judged.at => Some(unjudged),
            (Some(judged), _) => Some(judged),
            (None, unjudged) => unjudged.as_ref(),
        }
    }

    /// What a show answers with: the newest detail kept, while it reads
    /// as [`Self::summary`] does (see [`due::reads_as`]); a detail older
    /// than the summary sent beside it is no answer.
    pub(super) fn answer(&self) -> Option<&Detailed> {
        self.newest_detail().filter(|detailed| {
            self.summary
                .as_ref()
                .is_none_or(|summary| due::reads_as(&detailed.detail.summary, summary))
        })
    }

    /// A read of it outside a tick failed at `now` for `trouble`.
    pub(super) fn show_failed(&mut self, trouble: Trouble, now: u64) {
        self.trouble = Some(trouble);
        self.show_failed_at = Some(now);
    }

    /// Drops both details: no session watches the PR and no client shows it.
    pub(super) fn forget_details(&mut self) {
        self.detail = None;
        self.unjudged = None;
    }
}

impl Shared {
    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `change` on the state, then tells the daemon's reporter, once
    /// the state is released, that a session's view may differ. The one
    /// way to change what a view shows. Telling when nothing changed is
    /// free: a session's feed sends only a set that differs.
    pub(super) fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state();
        let changed = change(&mut state);
        *self.standings() = Standing::of_each(&state.sessions);
        drop(state);
        self.changed.notify_waiters();
        changed
    }

    /// As [`Self::update`], of what clients look at alone, which each list
    /// renews for every session it names.
    fn look<T>(&self, change: impl FnOnce(&mut Interest) -> T) -> T {
        let changed = change(&mut self.state().interest);
        self.changed.notify_waiters();
        changed
    }

    fn standings(&self) -> MutexGuard<'_, Arc<HashMap<SessionId, Standing>>> {
        let standings = self.standings.lock();
        standings.unwrap_or_else(PoisonError::into_inner)
    }

    /// The store, or [`PullRequestError::Store`] with why it is missing.
    pub(super) fn store(&self) -> Result<&PullRequestStore, PullRequestError> {
        self.store
            .as_ref()
            .map_err(|cause| PullRequestError::Store(cause.clone()))
    }

    /// Has `session`'s `record` saved; a failed save is logged, and what is in
    /// memory stands. Call with `state` held, so that the newest is saved last.
    pub(super) fn save(&self, session: &SessionId, record: &SessionRecord) {
        if let Ok(store) = &self.store {
            if let Err(error) = store.change(session, record) {
                tracing::warn!(%session, %error, "could not save the session's pull request record");
            }
        }
    }

    /// Waits until the last [`Self::save`] of `session`'s record is on disk,
    /// for who tells that it is kept. Call without `state`.
    pub(super) fn saved(&self, session: &SessionId) -> Result<(), PullRequestError> {
        self.store()?.saved(session).map_err(|error| {
            let error = format!("could not save this session's pull request record: {error}");
            PullRequestError::Store(error)
        })
    }

    /// Tells each session of `told`, which a tick queued news for, that it
    /// arrived, its inbox's waiters and the daemon's waker for unloaded
    /// sessions.
    pub(super) fn tell(&self, told: Vec<Told>) {
        for Told { session, notify } in told {
            notify.notify_waiters();
            // A closed channel means no waker runs: the news waits, queued,
            // for the session's next turn.
            let _ = self.wakes.send(session);
        }
    }

    /// A lease was taken or renewed: a new one wakes the poll loop, which
    /// reads what it made due. A renewal never pokes, so clients cannot
    /// raise the read rate.
    fn leased(&self, lease: Lease) {
        match lease {
            Lease::New => self.poke.notify_one(),
            Lease::Renewed => {}
        }
    }

    /// `session` linked a PR at `now`: when a lease on it lives, the PR is
    /// due at once, so the poll loop wakes. A link to a session no client
    /// looks at waits for the loop's next tick.
    pub(super) fn poke_if_leased(&self, state: &State, session: &SessionId, now: u64) {
        if state.interest.leased(session, now) {
            self.poke.notify_one();
        }
    }
}

impl PullRequests {
    /// The service over the records in the daemon's `state_dir`, reading
    /// through `forges`; tests give one scripted forge, as `gh`. A store
    /// that cannot open is logged, and yields a service whose tool
    /// operations fail with that cause.
    pub(crate) fn open(state_dir: &Path, forges: impl Into<ForgeRegistry>) -> Self {
        let forges = Arc::new(forges.into());
        let (store, records) = match PullRequestStore::open(state_dir) {
            Ok(store) => {
                let records = store.load_all();
                (Ok(store), records)
            }
            Err(error) => {
                let dir = state_dir.display();
                tracing::warn!(%dir, %error, "could not open the pull request records");
                let cause = format!("could not open rho's pull request records in {dir}: {error}");
                (Err(cause), Vec::new())
            }
        };
        let sessions = records
            .into_iter()
            .map(|(session, record)| (session, Entry::new(record)))
            .collect::<HashMap<_, _>>();
        let (wakes, wake_requests) = mpsc::unbounded_channel();
        Self(Arc::new(Shared {
            store,
            standings: Mutex::new(Standing::of_each(&sessions)),
            state: Mutex::new(State {
                sessions,
                ..State::default()
            }),
            forges,
            lines: Lines::default(),
            budgets: Arc::new(Budgets::default()),
            changed: Arc::new(Notify::new()),
            poke: Notify::new(),
            wakes,
            wake_requests: Mutex::new(Some(wake_requests)),
        }))
    }

    /// Which forge serves a host.
    pub(crate) fn forges(&self) -> &Arc<ForgeRegistry> {
        &self.0.forges
    }

    /// `session`'s handle. `cwd` resolves `#N` against its `origin`. One
    /// for a session the daemon can't wake with news is made
    /// [`PullRequestInbox::without_wakes`].
    pub(crate) fn inbox(&self, session: &SessionId, cwd: &Path) -> PullRequestInbox {
        PullRequestInbox::new(Arc::clone(&self.0), session.clone(), cwd.to_owned())
    }

    /// Polls every [`due::tick_period`], or sooner when a new lease pokes
    /// it, until `stopping` resolves; every read under way stops with it. A
    /// tick waits on the slowest host it reads, so the next starts without
    /// waiting for it.
    pub(crate) async fn run(&self, stopping: impl Future<Output = ()>) {
        tokio::pin!(stopping);
        let mut ticks = FuturesUnordered::new();
        loop {
            let period = due::tick_period(&self.0.state(), unix_ms());
            let period = tokio::time::sleep(period);
            tokio::pin!(period);
            loop {
                tokio::select! {
                    () = &mut stopping => return self.0.stop_reading(),
                    () = &mut period => break,
                    () = self.0.poke.notified() => break,
                    Some(()) = ticks.next() => {}
                }
            }
            ticks.push(self.tick(unix_ms()));
        }
    }

    /// One poll pass at `now` (unix milliseconds).
    pub(crate) async fn tick(&self, now: u64) {
        self.0.tick(now).await;
    }

    /// The sessions that got news, each once per tick, and those
    /// [`Self::request_wake`] named, for the daemon's waker of unloaded
    /// sessions. `Some` only the first time.
    pub(crate) fn take_wake_requests(&self) -> Option<mpsc::UnboundedReceiver<SessionId>> {
        self.0
            .wake_requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// How session `session`'s linked pull requests stand.
    pub(crate) fn standing(&self, session: &SessionId) -> Standing {
        let standings = self.standings();
        standings.get(session).copied().unwrap_or_default()
    }

    /// [`Self::standing`] of each session with a linked pull request, as of
    /// now. Never waits for a disk.
    pub(crate) fn standings(&self) -> Arc<HashMap<SessionId, Standing>> {
        Arc::clone(&self.0.standings())
    }

    /// Waits until the disk has every record, or failed to take it.
    pub(crate) fn all_saved(&self) {
        if let Ok(store) = &self.0.store {
            store.writer.all_saved();
        }
    }

    /// See [`RecordWriter::limit_waits`].
    ///
    /// [`RecordWriter::limit_waits`]: crate::app::record_writer::RecordWriter::limit_waits
    pub(crate) fn limit_waits(&self, until: std::time::Instant) {
        if let Ok(store) = &self.0.store {
            store.writer.limit_waits(until);
        }
    }

    /// Has the next save wait, once it told of itself, until the sender is
    /// dropped.
    #[cfg(test)]
    pub(crate) fn hold_next_save(
        &self,
    ) -> (mpsc::UnboundedReceiver<()>, std::sync::mpsc::Sender<()>) {
        let (begun, begins) = mpsc::unbounded_channel();
        let (release, held) = std::sync::mpsc::channel();
        let held = Mutex::new(Some((begun, held)));
        self.0.store().unwrap().writer.on_flush(move || {
            if let Some((begun, held)) = held.lock().unwrap().take() {
                let _ = begun.send(());
                let _ = held.recv();
            }
        });
        (begins, release)
    }

    /// Counts each wait for a record's file from now on.
    #[cfg(test)]
    pub(super) fn count_waits(&self) -> Arc<std::sync::atomic::AtomicUsize> {
        let waits = Arc::<std::sync::atomic::AtomicUsize>::default();
        let count = Arc::clone(&waits);
        let store = self.0.store().unwrap();
        *store.waits.lock().unwrap() = Some(Box::new(move |_| {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }));
        waits
    }

    /// Asks the daemon's waker to wake `session`, on the channel
    /// [`Self::take_wake_requests`] drains, as news does.
    pub(crate) fn request_wake(&self, session: &SessionId) {
        // A closed channel means no waker runs, as in [`Shared::tell`].
        let _ = self.0.wakes.send(session.clone());
    }

    /// How many news items were ever queued for `session`: it grows each
    /// time news is, so the daemon can tell a batch it has not acted on.
    /// 0 for a session that never had news.
    pub(crate) fn news_generation(&self, session: &SessionId) -> u64 {
        self.0
            .state()
            .sessions
            .get(session)
            .map_or(0, |entry| entry.record.news_generation())
    }

    /// Every session the service keeps anything of, in no particular
    /// order: links, watches, news, or a turn that asked for news.
    pub(crate) fn sessions(&self) -> Vec<SessionId> {
        self.0.state().sessions.keys().cloned().collect()
    }

    /// Whether `session` watches any pull request.
    pub(crate) fn watches(&self, session: &SessionId) -> bool {
        self.0
            .state()
            .sessions
            .get(session)
            .is_some_and(|entry| entry.record.watching().next().is_some())
    }

    /// The URLs of the pull requests `session` watches that no read has
    /// found merged or closed, in the order they were linked.
    pub(crate) fn watched_unmerged(&self, session: &SessionId) -> Vec<String> {
        self.0
            .state()
            .sessions
            .get(session)
            .map(|entry| {
                let watched = entry.record.watching().map(|(link, _)| link);
                watched
                    .filter(|link| link.awaits_merge())
                    .map(|link| link.url.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether `session` has news no turn has taken.
    pub(crate) fn has_news(&self, session: &SessionId) -> bool {
        self.0
            .state()
            .sessions
            .get(session)
            .is_some_and(|entry| entry.waiting().next().is_some())
    }

    /// A client lists `session` at `now` (unix milliseconds); `look` is
    /// what its workspace was found to have checked out. The lease lasts two
    /// periods of [`super::interest::LISTED_POLL`], and until then the
    /// session's linked PRs' summaries and its branch's lookup are read at
    /// that cadence. A new lease wakes the poller.
    pub(crate) fn list(&self, session: &SessionId, look: impl Into<Looked>, now: u64) {
        let lease = self.0.look(|interest| interest.list(session, look, now));
        self.0.leased(lease);
    }

    /// A client opened `session` at `now` (unix milliseconds): its unmerged
    /// links that wait for their hour as [`due::quiet`] ones are due now,
    /// unless they were read within [`super::poller::LINKED_POLL`].
    pub(crate) fn opened(&self, session: &SessionId, now: u64) {
        let mut state = self.0.state();
        let State {
            sessions,
            snapshots,
            ..
        } = &mut *state;
        let links = sessions
            .get(session)
            .map_or(&[][..], |entry| entry.record.links());
        for link in links
            .iter()
            .filter(|link| link.stood != Some(Stood::Merged))
        {
            if let Some(read) = snapshots.get_mut(&link.pr) {
                if due::quiet(read) && Cadence::Linked.due(read.asked_at, now) {
                    read.asked_at = None;
                    self.0.poke.notify_one();
                }
            }
        }
    }

    /// A client shows `target` of `session` at `now` (unix milliseconds);
    /// `look` is what its workspace was found to have checked out. Answers
    /// the target's detail: the branch's PR's or the linked PR's, `None`
    /// while there is none to answer with (see [`Snapshot::answer`]). Then
    /// leases the target at [`super::interest::SHOWN_POLL`]: after the read,
    /// so the tick a new lease wakes finds the target just asked rather than
    /// reading it again.
    ///
    /// It reads the forge first, in the host's line and through its budget
    /// guard, when [`due::show_reads`] says so: when `read` is
    /// [`ShowRead::Fresh`], or there is no detail to answer with and the
    /// last attempt did not fail within the shown cadence. A read that
    /// fails is kept as the target's trouble, and a paused host as its
    /// budget, for the view to show; the answer is then the detail kept,
    /// if it still reads as the PR's summary.
    ///
    /// # Errors
    ///
    /// [`PullRequestError::InvalidTarget`] when `target` is a PR not linked
    /// to `session`, or a folder its workspace follows no repository at.
    pub(crate) async fn show(
        &self,
        session: &SessionId,
        look: impl Into<Looked>,
        target: ShowTarget,
        read: ShowRead,
        now: u64,
    ) -> Result<Option<Detailed>, PullRequestError> {
        let shown =
            match target {
                ShowTarget::Branch => Shown::Branch,
                ShowTarget::Linked(pr) => {
                    let linked =
                        self.0.state().sessions.get(session).is_some_and(|entry| {
                            entry.record.links().iter().any(|link| link.pr == pr)
                        });
                    if !linked {
                        return Err(PullRequestError::InvalidTarget(format!(
                            "{pr} is not linked to this session"
                        )));
                    }
                    Shown::Linked(pr)
                }
                ShowTarget::Repo(folder) => Shown::Repo(folder),
            };
        // The checkout it shows, of those the view after it names.
        let mut look = look.into();
        let known = self.0.state().interest.known(session, look.clone());
        let mut own = shown.of(&known).cloned();
        if let (Shown::Repo(folder), None) = (&shown, &own) {
            return Err(PullRequestError::InvalidTarget(format!(
                "{} is not a repository on a branch in this session's folder{}",
                folder.display(),
                if look.cut_short.is_some() {
                    ", as far as rho could read it"
                } else {
                    ""
                }
            )));
        }
        let reads = show_of(&shown, own.as_ref())
            .is_some_and(|of| due::show_reads(&self.0.state(), of, read, now));
        let fresh = match (&shown, &mut own) {
            (Shown::Linked(pr), _) if reads => self.0.read_detail(pr, now).await.ok(),
            (Shown::Branch | Shown::Repo(_), Some(own)) if reads => {
                let by_commit_on = own.by_commit_on().map(str::to_owned);
                let looked = self.0.read_branch(own, read, now).await;
                // Its host's adapter goes by branch.
                if let (Some(host), None) = (by_commit_on, own.by_commit_on()) {
                    look.checkout.go_by_branch(&host);
                    self.0.update(|state| state.interest.go_by_branch(&host));
                }
                looked.ok().and_then(|looked| looked.detail)
            }
            (Shown::Linked(_) | Shown::Branch | Shown::Repo(_), _) => None,
        };
        let detail = fresh.or_else(|| {
            let state = self.0.state();
            let pr = match &shown {
                Shown::Linked(pr) => pr,
                Shown::Branch | Shown::Repo(_) => state.found_for(own.as_ref()?)?,
            };
            state.snapshots.get(pr)?.answer().cloned()
        });
        let lease = self
            .0
            .update(|state| state.interest.show(session, look, shown, now));
        self.0.leased(lease);
        Ok(detail)
    }

    /// Reads `pr` in full at `now` (unix milliseconds), whoever links it, in
    /// the host's line and through its budget guard. It links, watches and
    /// leases nothing; sessions that link `pr` already take what it read, as
    /// they do of any read.
    pub(crate) async fn read(&self, pr: &PrId, now: u64) -> Result<Detailed, PullRequestError> {
        let read = self.0.read_detail(pr, now).await;
        read.map_err(|error| refusal(error, &pr.repo.host))
    }

    /// Completes the next time any session's view may have changed.
    /// Subscribe before reading the views, so a change in between is not
    /// missed.
    pub(crate) fn changes(&self) -> impl Future<Output = ()> + Send + 'static {
        Arc::clone(&self.0.changed).notified_owned()
    }

    /// `session`'s pull requests as clients see them at `now` (unix
    /// milliseconds), from what was last read; see [`wire::session`].
    /// Never waits on a forge read.
    pub(crate) fn view(&self, session: &SessionId, now: u64) -> rho_protocol::SessionPullRequests {
        let budgets = &self.0.budgets;
        wire::session(&self.0.state(), |host| budgets.paused(host, now), session)
    }

    /// Nothing about a pull request wakes `session` any more, until it watches
    /// one anew: its watches end, and news that waits is dropped.
    pub(crate) fn end_watches(&self, session: &SessionId) {
        self.0.update(|state| {
            if let Some(entry) = state.sessions.get_mut(session) {
                entry.record.end_watches();
                self.0.save(session, &entry.record);
            }
        });
        // Ended in memory; a failed save is logged.
        let _ = self.0.saved(session);
    }

    /// `session` was deleted: drops its record, from memory and disk, and
    /// what clients looked at of it.
    pub(crate) fn forget(&self, session: &SessionId) {
        self.0.update(|state| {
            state.sessions.remove(session);
            state.interest.forget(session);
            if let Ok(store) = &self.0.store {
                if let Err(error) = store.forget(session) {
                    tracing::warn!(%session, %error, "could not delete the session's pull request record");
                }
            }
        });
        // Gone before the delete is told; a failure is logged.
        let _ = self.0.saved(session);
    }
}

/// What a show of `shown` reads, whose checkout is `own` ([`Shown::of`]);
/// `None` with nothing to look up.
fn show_of<'a>(shown: &'a Shown, own: Option<&'a Checkout>) -> Option<ShowOf<'a>> {
    match shown {
        Shown::Linked(pr) => Some(ShowOf::Linked(pr)),
        Shown::Branch | Shown::Repo(_) => own?.branch().map(ShowOf::Branch),
    }
}

impl fmt::Debug for PullRequests {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PullRequests")
            .finish_non_exhaustive()
    }
}

/// Now, in unix milliseconds, as every PR time is kept.
///
/// Read only at the edges: the poll loop, the daemon's request handlers
/// and reporter, and the agent's PR tools. Everything below them takes
/// `now`, so tests pass their own.
pub(crate) fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}
