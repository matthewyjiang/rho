//! One session's side of the PR service: [`PullRequestInbox`]. Its news
//! half has the shape of `tools/ui/host.rs`'s `SurfaceHost`
//! (`has_news`/`news_owned`/`take_news`/`restore_news`, plus `acknowledge`
//! for the durable removal); its tool half links and watches pull requests
//! for the session's agent.

use std::{collections::HashMap, fmt, path::PathBuf, sync::Arc, time::Duration};

use rho_sdk::SessionId;

use super::{
    adapter::run::{AdapterFailed, FailedAs},
    checkout::{Checkout, Worktree},
    gh::ReadError,
    model::{Mergeable, PrDetail, PrId, PrState, Rollup, ThreadState},
    news,
    poller::{DetailError, BUDGET_FLOOR, WATCHES_PER_SESSION},
    record::{LinkOrigin, Stood},
    service::{Detailed, Entry, Shared},
    shared_read::{shared, NotShared},
    state::{CheckTally, End, Gate, News, WatchState},
    target::{self, Named},
    watch,
};
use crate::app::bot::ChannelSession;

/// One session's handle on the PR service. Cheap to clone.
#[derive(Clone)]
pub(crate) struct PullRequestInbox {
    pub(super) shared: Arc<Shared>,
    session: SessionId,
    /// The session's workspace, whose `origin` resolves `#N`.
    cwd: PathBuf,
    /// Of a session that answers in a channel of the bot, which holds it to
    /// the projects shared there.
    channel: Option<ChannelSession>,
    /// Whether the daemon wakes the session with a watch's news.
    wakes: bool,
}

/// News a turn took: [`Self::prompt`] for the model, and each item's
/// `News::card` for clients.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NewsBatch {
    /// Oldest first.
    pub(crate) news: Vec<News>,
    /// Older news the queue dropped, which the wake should mention.
    pub(crate) dropped: u32,
}

impl NewsBatch {
    pub(crate) fn is_empty(&self) -> bool {
        self.news.is_empty()
    }

    /// Its text for the model of `inbox`'s session; see [`news::prompt`].
    pub(crate) fn prompt(&self, inbox: &PullRequestInbox) -> String {
        news::prompt(&self.news, self.dropped, inbox.may_watch())
    }

    /// The seqs of its news.
    fn seqs(&self) -> Vec<u64> {
        self.news.iter().map(|news| news.seq).collect()
    }
}

/// A watch as `watch_pull_request` reports it: the baseline the agent
/// should handle before it ends its turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Watched {
    pub(crate) pr: PrId,
    pub(crate) url: String,
    pub(crate) state: PrState,
    /// The head commit's oid; empty when an adapter didn't say.
    pub(crate) head: String,
    pub(crate) checks: CheckCounts,
    /// How they stand together, as the forge says.
    pub(crate) rollup: Rollup,
    /// Which checks must pass, and how many there are.
    pub(crate) gate: Gate,
    pub(crate) gate_checks: u32,
    pub(crate) mergeable: Mergeable,
    /// Comments and reviews, those on lines of code included, as far as
    /// the read counted them.
    pub(crate) comments: u32,
    /// Review threads not resolved, among those the read listed.
    pub(crate) unresolved_threads: u32,
    /// Whether this call started the watch; `false` when it was on already,
    /// and kept as it was.
    pub(crate) started: bool,
}

/// A PR's checks by how they stand. `total` may exceed the sum: a read
/// lists the first checks only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CheckCounts {
    pub(crate) total: u32,
    /// Passed, neutral or skipped.
    pub(crate) passed: u32,
    /// Running or waiting to run.
    pub(crate) running: u32,
    /// Failed or cancelled.
    pub(crate) failed: u32,
    /// Workflows whose checks are still to come, which rho waits on too.
    pub(crate) queued_workflows: u32,
    /// Check suites the read left out, any of which may be such a workflow.
    pub(crate) unread_suites: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unwatched {
    pub(crate) pr: PrId,
    /// Whether it was watched; it stays linked either way.
    pub(crate) was_watched: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Linked {
    pub(crate) pr: PrId,
    pub(crate) url: String,
    /// Whether this call linked it; `false` when it was linked already.
    pub(crate) new: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unlinked {
    pub(crate) pr: PrId,
    /// Whether it was linked.
    pub(crate) was_linked: bool,
}

/// One linked pull request, as `list_session_pull_requests` shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ListedPullRequest {
    pub(crate) pr: PrId,
    pub(crate) url: String,
    pub(crate) origin: LinkOrigin,
    pub(crate) watched: bool,
    pub(crate) comments_paused: bool,
    /// rho's last read of it; `None` before the first.
    pub(crate) last_read: Option<LastRead>,
    /// Why the last read of it failed, if it did.
    pub(crate) trouble: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LastRead {
    pub(crate) state: PrState,
    pub(crate) rollup: Rollup,
    /// How long ago it was read.
    pub(crate) age: Duration,
}

/// Why a PR tool call did nothing. Each names its cause, and a limit names
/// itself and the asked value.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum PullRequestError {
    #[error("the pull request is already {}, so there is nothing to watch; it stays linked to this session", .state.word())]
    AlreadyEnded { state: PrState },
    /// Why there is no `gh` to run for the host.
    #[error("the daemon's machine has no gh, GitHub's CLI, to run for this pull request: {0}; install it and sign in with `gh auth login`, or correct the host's entry in [forges] in config.toml, then try again")]
    NotInstalled(String),
    #[error("gh on the daemon's machine is not signed in to {host}; run `gh auth login --hostname {host}` there, then try again")]
    SignedOut { host: String },
    #[error("GitHub allows this account {remaining} more points until {}, at or below rho's floor of {floor}; try again then", utc(*.resets_at))]
    Budget {
        remaining: u32,
        floor: u32,
        /// Unix seconds.
        resets_at: i64,
    },
    #[error("this session would watch {asked} pull requests, over its limit of {limit}; call unwatch_pull_request on one first")]
    TooManyWatches { limit: usize, asked: usize },
    /// As [`super::registry::no_forge`] says it.
    #[error("{0}")]
    NoForge(String),
    /// In the forge's words.
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    InvalidTarget(String),
    #[error("could not read the pull request: {0}")]
    Read(String),
    #[error("{0}")]
    Store(String),
    #[error(transparent)]
    NotShared(#[from] NotShared),
}

impl PullRequestInbox {
    pub(super) fn new(shared: Arc<Shared>, session: SessionId, cwd: PathBuf) -> Self {
        Self {
            shared,
            session,
            cwd,
            channel: None,
            wakes: true,
        }
    }

    /// It for a session nothing wakes, which may link pull requests but not
    /// watch them.
    pub(crate) fn without_wakes(self) -> Self {
        Self {
            wakes: false,
            ..self
        }
    }

    /// Whether its session may watch pull requests: the daemon wakes it.
    pub(crate) fn may_watch(&self) -> bool {
        self.wakes
    }

    /// It for `channel`, whose people it only tells of pull requests of the
    /// projects shared there.
    pub(crate) fn in_channel(self, channel: ChannelSession) -> Self {
        Self {
            channel: Some(channel),
            ..self
        }
    }

    /// The channel its session answers in, if it does in one.
    pub(crate) fn channel(&self) -> Option<&ChannelSession> {
        self.channel.as_ref()
    }

    /// Whether the session watches any pull request, whose news may still
    /// wake it.
    pub(crate) fn watches(&self) -> bool {
        self.shared
            .state()
            .sessions
            .get(&self.session)
            .is_some_and(|entry| entry.record.watching().next().is_some())
    }

    /// Whether news waits that no turn has taken.
    pub(crate) fn has_news(&self) -> bool {
        self.shared
            .state()
            .sessions
            .get(&self.session)
            .is_some_and(|entry| entry.waiting().next().is_some())
    }

    /// Completes when news arrives or is put back. Subscribe before
    /// checking [`Self::has_news`], so news in between is not missed.
    /// Makes the session an entry if it has none; a tick drops it again
    /// once nothing waits on it and it never had links or news.
    pub(crate) fn news_owned(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let mut state = self.shared.state();
        Arc::clone(&state.entry(&self.session).notify).notified_owned()
    }

    /// Takes the news that waits, oldest first, and marks it in flight: it
    /// stays queued, and on disk, until [`Self::acknowledge`], and is not
    /// offered again until [`Self::restore_news`].
    pub(crate) fn take_news(&self) -> NewsBatch {
        let mut state = self.shared.state();
        let Some(entry) = state.sessions.get_mut(&self.session) else {
            return NewsBatch::default();
        };
        let news: Vec<News> = entry.waiting().cloned().collect();
        if news.is_empty() {
            return NewsBatch::default();
        }
        entry.in_flight.extend(news.iter().map(|news| news.seq));
        NewsBatch {
            news,
            dropped: entry.record.news_dropped(),
        }
    }

    /// Puts back news a turn took and did not deliver. An empty batch
    /// returns at once, without telling waiters: a turn drops one on every
    /// pass, and telling would spin it.
    pub(crate) fn restore_news(&self, batch: &NewsBatch) {
        if batch.is_empty() {
            return;
        }
        let notify = {
            let mut state = self.shared.state();
            let Some(entry) = state.sessions.get_mut(&self.session) else {
                return;
            };
            entry.release(&batch.seqs());
            Arc::clone(&entry.notify)
        };
        notify.notify_waiters();
    }

    /// Removes delivered news for good, once the turn that carried it was
    /// applied. A failed save is logged and the removal stands in memory:
    /// after a crash the news is told once more, which at-least-once
    /// delivery allows.
    pub(crate) fn acknowledge(&self, batch: &NewsBatch) {
        if batch.is_empty() {
            return;
        }
        let mut state = self.shared.state();
        let Some(entry) = state.sessions.get_mut(&self.session) else {
            return;
        };
        let seqs = batch.seqs();
        entry.release(&seqs);
        entry.record.acknowledge(&seqs);
        let merged = batch
            .news
            .iter()
            .filter(|news| matches!(news.end, Some(End::Merged { .. })))
            .map(|news| news.at)
            .max();
        if merged.is_some() {
            entry.merge_told = merged;
        }
        let _ = self.shared.save(&self.session, &entry.record);
    }

    /// When rho found the newest merge that acknowledged news told the
    /// session's agent of, in unix milliseconds, taken: `None` until a turn
    /// delivers news that a watch ended merged, and again once taken. Also
    /// `None`, and still taken, while a pull request linked to the session
    /// has not merged, as one its agent linked in that turn: its work is
    /// not over.
    pub(crate) fn take_merge_told(&self) -> Option<u64> {
        let mut state = self.shared.state();
        let entry = state.sessions.get_mut(&self.session)?;
        let told = entry.merge_told.take()?;
        entry.record.all_merged().then_some(told)
    }

    /// Whether every linked pull request the session's work waits on has
    /// merged, and one has, as the daemon marks a session done when they
    /// have ([`super::record::SessionRecord::all_merged`]).
    pub(crate) fn all_merged(&self) -> bool {
        self.shared
            .state()
            .sessions
            .get(&self.session)
            .is_some_and(|entry| entry.record.all_merged())
    }

    /// Whether no linked pull request the session's work waits on is left
    /// unmerged, as of a session with none, which is how a session that
    /// reports to its starter settles on its report that it is done
    /// ([`super::record::SessionRecord::none_unmerged`]).
    pub(crate) fn none_unmerged(&self) -> bool {
        self.shared
            .state()
            .sessions
            .get(&self.session)
            .is_none_or(|entry| entry.record.none_unmerged())
    }

    /// Looks up at `now` (unix milliseconds) the branch that `checkout`,
    /// what the session's workspace has checked out, is on in a worktree of
    /// the session's own, or in each it holds, and links the pull request it
    /// finds as a tick's lookup would (see
    /// `poller::link_branch_pull_requests`). Nothing for a shared checkout,
    /// or one on no branch to look up. Whether the forge answered for each: a
    /// branch it didn't answer for may have a pull request nothing links.
    #[must_use]
    pub(crate) async fn look_up_own_branches(&self, checkout: Checkout, now: u64) -> bool {
        let each = match checkout {
            Checkout::Repos { repos, .. } => repos.into_iter().map(|repo| repo.checkout).collect(),
            branch @ Checkout::Branch { .. } => vec![branch],
            Checkout::NotGit
            | Checkout::Detached { .. }
            | Checkout::NoForge { .. }
            | Checkout::DefaultBranch { .. } => Vec::new(),
        };
        let mut answered = true;
        for checkout in each {
            if let Checkout::Branch {
                worktree: Worktree::Own { added_at },
                ..
            } = checkout
            {
                let looked =
                    (self.shared).look_up_own_branch(&self.session, checkout, added_at, now);
                answered &= looked.await.is_ok();
            }
        }
        answered
    }

    /// The PR `target` names in the session's workspace, as
    /// [`target::resolve`] reads it. It may wait on a forge adapter, up to a
    /// minute for each of two calls.
    pub(crate) async fn resolve(&self, target: &str) -> Result<Named, PullRequestError> {
        if let Some(channel) = &self.channel {
            let projects = channel.projects().await;
            let pr = shared(&self.shared.forges, target, &projects).await?;
            let url = pr.to_string();
            return Ok(Named { pr, url });
        }
        let (mut links, elsewhere) = {
            let state = self.shared.state();
            let own = state.sessions.get(&self.session);
            let own = own.map_or_else(Vec::new, |entry| entry.record.links().to_vec());
            let mut linked = state
                .sessions
                .values()
                .flat_map(|entry| entry.record.links());
            let elsewhere = linked.find(|link| target::names_as_made_up(target, &link.pr));
            (own, elsewhere.cloned())
        };
        // rho gave the URL it made up for another session's link to whoever
        // linked it, who may name the pull request by it here. It makes one
        // up only on a host with an adapter: on any other it is some page's.
        if let Some(link) = elsewhere {
            if self
                .shared
                .forges
                .adapter(&link.pr.repo.host)
                .await
                .is_some()
            {
                links.push(link);
            }
        }
        target::resolve(&self.shared.forges, target, &self.cwd, &links).await
    }

    /// `pr` read at `now`, or why it couldn't be, as the session may be told.
    pub(super) async fn read_detail(
        &self,
        pr: &PrId,
        now: u64,
    ) -> Result<Detailed, PullRequestError> {
        let read = self.shared.read_detail(pr, now).await;
        read.map_err(|error| match self.channel {
            Some(_) => NotShared::of(&error, pr.clone()).into(),
            None => refusal(error, &pr.repo.host),
        })
    }

    /// Watches `target` for the session, linking it first, at `now` (unix
    /// milliseconds). Reads the PR once as the watch's baseline, which is
    /// not news. A PR watched already keeps its watch as it is.
    pub(crate) async fn watch(&self, target: &str, now: u64) -> Result<Watched, PullRequestError> {
        self.shared.store()?;
        let Named { pr, .. } = self.resolve(target).await?;
        let known = {
            let state = self.shared.state();
            let watching = self.watching(&state.sessions, &pr)?;
            let snapshot = state.snapshots.get(&pr);
            watching.then(|| snapshot.and_then(|s| s.newest_detail().map(|d| d.detail.clone())))
        };
        if let Some(Some(detail)) = known {
            return Ok(Watched::of(&detail, /*started*/ false));
        }
        let detail = self.read_detail(&pr, now).await?.detail;
        let ended = matches!(detail.summary.state, PrState::Merged | PrState::Closed);
        let started = self.shared.update(|state| {
            let watching = self.watching(&state.sessions, &pr)?;
            let entry = state.entry(&self.session);
            let url = detail.summary.url.clone();
            let linked = entry
                .record
                .link(pr.clone(), url, LinkOrigin::Agent, now / 1000);
            let started = !watching && !ended;
            if started {
                if let Some(link) = entry.record.link_mut(&pr) {
                    let baseline = watch::evaluate(&WatchState::new(now), &detail, now);
                    link.watch = Some(baseline.next);
                    link.told_head = link.watch.as_ref().and_then(|watch| watch.head_oid.clone());
                    link.told_seen = link.watch.as_ref().and_then(|watch| watch.seen.clone());
                    // Read open just now. Only the tick keeps an end, so
                    // it finds each merge.
                    link.stood = Some(Stood::Open);
                }
            }
            if linked || started {
                // The watch runs in memory; a failed save is logged.
                let _ = self.shared.save(&self.session, &entry.record);
                // A new watch, of a PR linked already too, may be of the PR
                // the session's agent just opened for its branch.
                state.recheck_branch(&self.session, &pr);
                self.shared.poke_if_leased(state, &self.session, now);
            }
            Ok::<_, PullRequestError>(started)
        })?;
        if ended {
            return Err(PullRequestError::AlreadyEnded {
                state: detail.summary.state,
            });
        }
        Ok(Watched::of(&detail, started))
    }

    /// Stops watching `target`; it stays linked.
    pub(crate) async fn unwatch(&self, target: &str) -> Result<Unwatched, PullRequestError> {
        self.shared.store()?;
        let Named { pr, .. } = self.resolve(target).await?;
        let was_watched = self.shared.update(|state| {
            let Some(entry) = state.sessions.get_mut(&self.session) else {
                return false;
            };
            let was_watched = entry
                .record
                .link_mut(&pr)
                .and_then(|link| link.watch.take())
                .is_some();
            if was_watched {
                // Polling stopped in memory; a failed save is logged.
                let _ = self.shared.save(&self.session, &entry.record);
            }
            was_watched
        });
        Ok(Unwatched { pr, was_watched })
    }

    /// Links the PR `target` names ([`Self::resolve`]) as
    /// [`Self::link_named`] does.
    pub(crate) async fn link(
        &self,
        target: &str,
        origin: LinkOrigin,
        now: u64,
    ) -> Result<Linked, PullRequestError> {
        self.shared.store()?;
        let named = self.resolve(target).await?;
        self.link_named(named, origin, now)
    }

    /// Links the PR `named` to the session as `origin` asked, unwatched, at
    /// `now` (unix milliseconds). The poller reads it at its next tick, and
    /// from then at its linked cadence until it ends; a link to a session a
    /// client looks at wakes the poller to read it at once.
    pub(crate) fn link_named(
        &self,
        Named { pr, url }: Named,
        origin: LinkOrigin,
        now: u64,
    ) -> Result<Linked, PullRequestError> {
        self.shared.store()?;
        let new = self.shared.update(|state| {
            let entry = state.entry(&self.session);
            // Changed in a copy until it is saved, so a retry after a failed
            // save finds the change still to make.
            let mut record = entry.record.clone();
            let new = record.link(pr.clone(), url.clone(), origin, now / 1000);
            if new {
                self.shared
                    .save(&self.session, &record)
                    .map_err(PullRequestError::Store)?;
                entry.record = record;
                state.recheck_branch(&self.session, &pr);
                self.shared.poke_if_leased(state, &self.session, now);
            }
            Ok::<_, PullRequestError>(new)
        })?;
        Ok(Linked { pr, url, new })
    }

    /// Unlinks the PR `target` names ([`Self::resolve`]) as
    /// [`Self::unlink_named`] does.
    pub(crate) async fn unlink(&self, target: &str) -> Result<Unlinked, PullRequestError> {
        self.shared.store()?;
        let named = self.resolve(target).await?;
        self.unlink_named(named)
    }

    /// Unlinks the PR `named` from the session, ending its watch if it has
    /// one.
    pub(crate) fn unlink_named(
        &self,
        Named { pr, .. }: Named,
    ) -> Result<Unlinked, PullRequestError> {
        self.shared.store()?;
        let was_linked = self.shared.update(|state| {
            let Some(entry) = state.sessions.get_mut(&self.session) else {
                return Ok(false);
            };
            // Changed in a copy until it is saved, as in `link`.
            let mut record = entry.record.clone();
            let was_linked = record.unlink(&pr);
            if was_linked {
                self.shared
                    .save(&self.session, &record)
                    .map_err(PullRequestError::Store)?;
                entry.record = record;
            }
            Ok::<_, PullRequestError>(was_linked)
        })?;
        Ok(Unlinked { pr, was_linked })
    }

    /// The session's linked pull requests, in the order they were linked,
    /// with rho's last read of each as of `now` (unix milliseconds).
    pub(crate) fn list(&self, now: u64) -> Vec<ListedPullRequest> {
        let state = self.shared.state();
        let Some(entry) = state.sessions.get(&self.session) else {
            return Vec::new();
        };
        entry
            .record
            .links()
            .iter()
            .map(|link| {
                let snapshot = state.snapshots.get(&link.pr);
                let last_read = snapshot.and_then(|snapshot| {
                    let summary = snapshot.summary.as_ref()?;
                    Some(LastRead {
                        state: summary.state,
                        rollup: summary.change.rollup,
                        age: Duration::from_millis(now.saturating_sub(snapshot.read_at?)),
                    })
                });
                ListedPullRequest {
                    pr: link.pr.clone(),
                    url: link.url.clone(),
                    origin: link.origin,
                    watched: link.watch.is_some(),
                    last_read,
                    comments_paused: link.watch.is_some()
                        && snapshot.is_some_and(|read| read.viewer_unavailable()),
                    trouble: snapshot
                        .and_then(|snapshot| snapshot.trouble.as_ref())
                        .map(ToString::to_string),
                }
            })
            .collect()
    }

    /// Whether the session watches `pr`; refuses a watch past
    /// [`WATCHES_PER_SESSION`] when it does not.
    fn watching(
        &self,
        sessions: &HashMap<SessionId, Entry>,
        pr: &PrId,
    ) -> Result<bool, PullRequestError> {
        let Some(entry) = sessions.get(&self.session) else {
            return Ok(false);
        };
        if entry.record.watching().any(|(link, _)| link.pr == *pr) {
            return Ok(true);
        }
        let asked = entry.record.watching().count() + 1;
        if asked > WATCHES_PER_SESSION {
            return Err(PullRequestError::TooManyWatches {
                limit: WATCHES_PER_SESSION,
                asked,
            });
        }
        Ok(false)
    }
}

impl fmt::Debug for PullRequestInbox {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PullRequestInbox")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl Watched {
    fn of(detail: &PrDetail, started: bool) -> Self {
        let tally = CheckTally::of(detail);
        let checks = CheckCounts {
            total: detail.checks_total,
            passed: tally.passed,
            running: tally.running,
            failed: tally.failed,
            queued_workflows: tally.queued_workflows,
            unread_suites: detail.unread_suites,
        };
        let (gate, gate_checks) = match watch::gate_of(&detail.checks) {
            // Every check, the unread ones too.
            (Gate::All, _) => (Gate::All, detail.checks_total),
            (Gate::Required, required) => (
                Gate::Required,
                u32::try_from(required.len()).unwrap_or(u32::MAX),
            ),
        };
        let thread_comments = detail.threads.iter().map(|thread| {
            u32::try_from(thread.comments.len())
                .unwrap_or(u32::MAX)
                .saturating_add(thread.more_comments)
        });
        let comments = u32::try_from(detail.posts.len())
            .unwrap_or(u32::MAX)
            .saturating_add(detail.older_posts)
            .saturating_add(thread_comments.fold(0, u32::saturating_add));
        Self {
            pr: detail.summary.id.clone(),
            url: detail.summary.url.clone(),
            state: detail.summary.state,
            head: detail.summary.change.head_oid.clone(),
            checks,
            rollup: detail.summary.change.rollup,
            gate,
            gate_checks,
            mergeable: detail.mergeable(),
            comments,
            unresolved_threads: u32::try_from(
                detail
                    .threads
                    .iter()
                    .filter(|thread| thread.state != ThreadState::Resolved)
                    .count(),
            )
            .unwrap_or(u32::MAX),
            started,
        }
    }
}

/// Why a PR on `host` could not be read for a watch's baseline, or for
/// whoever asked ([`super::PullRequests::read`]).
pub(super) fn refusal(error: DetailError, host: &str) -> PullRequestError {
    match error {
        DetailError::Paused(budget) => PullRequestError::Budget {
            remaining: budget.remaining,
            floor: BUDGET_FLOOR,
            resets_at: budget.resets_at,
        },
        DetailError::Refused(why) => PullRequestError::NotFound(why),
        DetailError::Failed(ReadError::NotInstalled(why)) => PullRequestError::NotInstalled(why),
        DetailError::Failed(ReadError::SignedOut(_)) => PullRequestError::SignedOut {
            host: host.to_owned(),
        },
        DetailError::Failed(ReadError::NoForge(why)) => PullRequestError::NoForge(why),
        DetailError::Failed(ReadError::Adapter(AdapterFailed {
            kind: FailedAs::NotFound,
            message,
        })) => PullRequestError::NotFound(message),
        DetailError::Failed(
            ReadError::Failed(why) | ReadError::Adapter(AdapterFailed { message: why, .. }),
        ) => PullRequestError::Read(why),
    }
}

/// `at` (unix seconds) as a UTC time.
pub(super) fn utc(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).map_or_else(
        || format!("unix time {at}"),
        |at| at.format("%Y-%m-%d %H:%M UTC").to_string(),
    )
}
