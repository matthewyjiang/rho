//! The poller: one pass over what is due ([`Shared::tick`]), the reads a
//! watch's baseline and a client's show make themselves
//! ([`Shared::read_detail`], [`Shared::read_branch`]). All of them wait in
//! their host's line ([`super::line`]), whose task reads one batch at a time.
//!
//! A tick reads each host, apart from the others, once for what [`due`] says is due: branch
//! lookups, cheap summaries, and the full detail of those that need it. A
//! watched or shown PR whose summary shows it changed since its last detail,
//! the PR a shown branch's lookup found included, gets its detail in a
//! second query. It goes in batches ([`Pass`]), each kept, and every watch
//! evaluated against it, before the next starts. A session is told once no
//! batch left holds a pull request it watches, so one wake carries all of its
//! news from the host.
//!
//! With no client asking, a PR linked and not watched is still read, at
//! [`LINKED_POLL`], until a read finds it merged or closed: the session
//! whose linked pull requests have all merged is told to the daemon, which
//! marks it done. The pull request of the branch a session's own worktree
//! has counts once a lookup finds it open, or finds it merged and opened
//! after the worktree was added: the tick links it
//! ([`link_branch_pull_requests`]).

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use futures_util::future::join_all;
use rho_sdk::SessionId;

use super::{
    checkout::{Checkout, Worktree},
    due::{self, Due},
    gh::ReadError,
    line::Want,
    model::{BranchId, Budget, FetchPlan, Found, PrDetail, PrId, PrSummary, RepoId},
    reader::Reader,
    reads::{keep, read_into, Read, Reads, SILENT_READS},
    record::{LinkOrigin, SessionRecord, Stood, NEWS_PER_SESSION},
    service::{AllMerged, Applied, Detailed, Shared, ShowRead, State, Told, Trouble},
    state::{CheckTally, News},
    watch::{self, Report},
};

/// How often the poller reads watched pull requests: a cadence, not a cap.
///
/// Receipt (2026-12-23, matthewyjiang/rho): a query of up to 100 linked
/// summaries costs 1 point, so a quiet tick a minute is 60 points an hour,
/// 1.2% of GitHub's 5,000. While checks run each tick reads details
/// instead: 25 of them cost 17 points, 1,020 an hour. rho's own CI run took
/// 21 min 40 s (rho-ui `pull_requests.rs:32-34`), about 22 ticks.
/// `list_session_pull_requests` shows each PR's read age.
pub(crate) const WATCH_POLL: Duration = Duration::from_secs(60);

/// How often the poller reads a linked pull request that no session
/// watches and no client asks about, to find its merge: a cadence, not a
/// cap. It stops once a read finds the pull request merged or closed.
///
/// Receipt: [`super::interest::LISTED_POLL`]'s, whose query this is. Up to
/// 100 links cost 1 point (`gh_query::SUMMARIES_PER_QUERY`), and a
/// host's linked reads go together (see `due::due`), so every open link on
/// a host costs 12 points an hour together, 0.24% of GitHub's 5,000, and
/// 12 more for each further 100, which [`Shared::start_pass`] logs. A new link
/// is read at the next tick, the host's others with it: one more query. A
/// merge is marked at most this long after it happens.
pub(crate) const LINKED_POLL: Duration = Duration::from_secs(300);

/// The rate-limit points rho leaves a host's account: at or below this, it
/// reads nothing from that host until the limit resets.
///
/// Receipt: rho-ui's `BUDGET_FLOOR` (`pull_requests.rs:43-47`), which keeps
/// points for the user's own `gh` and tools. At [`WATCH_POLL`] it holds back
/// 50 quiet ticks. The budget is checked before each query, and the dearest
/// costs [`DEAREST_MEASURED_COST`], so none takes it below 28. When it is hit,
/// `watch_pull_request` refuses with the remaining points, this floor and
/// the reset time, and the daemon logs one `warn` per pause.
pub(crate) const BUDGET_FLOOR: u32 = 50;

/// The most pull requests one session may watch at once.
///
/// Receipt: 25 full details in one query, the most it asks
/// (`gh_query::DETAILS_PER_QUERY`), cost 17 points and took 3.2 s (443 KB)
/// on 2026-12-23; a session's worst tick stays one measured query. A
/// tripwire: a 26th watch is refused at check time with this limit and the
/// asked count.
pub(crate) const WATCHES_PER_SESSION: usize = 25;

/// A query's rate-limit cost above which the poller warns. The dearest query
/// `gh_query::split` makes, 100 branches (6 points) and 25 full details (17),
/// cost 23 points on 2026-12-23. A cost above it means that a query asks for
/// more than when it was measured, or that GitHub counts anew: the receipts
/// above are wrong, so measure them again.
pub(super) const DEAREST_MEASURED_COST: u32 = 23;

/// One pass of the poll over a host, planned once, read a batch at a time.
pub(super) struct Pass {
    /// The batches still to read.
    rest: VecDeque<FetchPlan>,
    /// See [`Due::wants_detail`] and [`Due::shown_branches`].
    wants_detail: HashSet<PrId>,
    shown_branches: HashSet<BranchId>,
    /// The sessions with news that aren't told yet.
    told: Vec<Told>,
    /// The batches since the host last answered anything, and the
    /// repositories they asked about.
    silent_batches: usize,
    silent: HashSet<RepoId>,
}

/// Each host's budget as its last answer told it. [`super::reader::Reader`]
/// is its one writer; anything may read it without waiting on a read in
/// flight.
#[derive(Debug, Default)]
pub(super) struct Budgets(Mutex<HashMap<String, Budget>>);

impl Budgets {
    /// `host`'s budget, when it is at or below [`BUDGET_FLOOR`] and has not
    /// reset by `now` (unix milliseconds): reads of that host wait.
    pub(super) fn paused(&self, host: &str, now: u64) -> Option<Budget> {
        let budgets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let budget = budgets.get(host)?;
        let now = i64::try_from(now / 1000).unwrap_or(i64::MAX);
        (budget.remaining <= BUDGET_FLOOR && now < budget.resets_at).then(|| budget.clone())
    }

    pub(super) fn keep(&self, host: &str, budget: Budget) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(host.to_owned(), budget);
    }
}

/// Why [`Shared::read_detail`] has no detail. A watch refuses to start
/// with it (see `PullRequestInbox::watch`); a show keeps it as trouble.
pub(super) enum DetailError {
    /// The host's budget is at the floor; nothing was read.
    Paused(Budget),
    /// The forge answered without it, in its words.
    Refused(String),
    Failed(ReadError),
}

/// What [`Shared::read_branch`] read.
pub(super) struct LookedUp {
    /// The PR the lookup found.
    found: Option<PrSummary>,
    /// That PR in full, when that was read too.
    pub(super) detail: Option<Detailed>,
    /// When the lookup was, in unix milliseconds.
    at: u64,
}

/// A lookup the forge gave no answer to, which the next try may get: its
/// host is paused, or the read failed for no [`ReadError::definite`] cause.
#[derive(Debug)]
pub(super) struct NoAnswer;

impl Shared {
    /// One poll pass at `now` (unix milliseconds); see the module docs. Each
    /// host is read, and what it answered applied, on its own, so one that
    /// hangs holds up no other.
    pub(super) async fn tick(self: &Arc<Self>, now: u64) {
        let hosts: Vec<String> = due::due(&self.state(), now).into_keys().collect();
        // What reads outside a tick left to tell, and what no one asks for
        // any more: neither waits on a host.
        let applied = self.update(|state| self.apply(state, &Reads::default(), now));
        self.tell(applied);
        join_all(hosts.iter().map(|host| self.poll(host, now))).await;
    }

    /// Plans a pass over what is due at `now` of `reader`'s host; `None` when
    /// it reads nothing.
    pub(super) async fn start_pass(&self, reader: &Reader, now: u64) -> Option<Pass> {
        let host = reader.host();
        if reader.paused(now).is_some() {
            return None;
        }
        // Asked only now: a read this one waited on may have answered it.
        let mut due = due::due(&self.state(), now).remove(host)?;
        if due.plan.goes_by_commit() {
            match reader.goes_by_branch().await {
                Ok(false) => {}
                // Planned again before anything is asked: the branches are
                // looked up by name, each once and only if that is due.
                Ok(true) => {
                    due = self.update(|state| {
                        state.interest.go_by_branch(host);
                        due::due(state, now).remove(host)
                    })?;
                }
                // The read would ask `describe` again, and may hang on it.
                Err(error) => {
                    let mut reads = Reads::default();
                    reads.fail(host, &due.plan, &error);
                    let applied = self.update(|state| self.apply(state, &reads, now));
                    self.tell(applied);
                    return None;
                }
            }
        }
        let Due {
            plan,
            wants_detail,
            shown_branches,
        } = due;
        let rest = VecDeque::from(reader.batches(plan).await);
        if rest.len() > 1 {
            tracing::info!(
                host,
                batches = rest.len(),
                "reading what is due of this host's pull requests takes more than one batch"
            );
        }
        Some(Pass {
            rest,
            wants_detail,
            shown_branches,
            told: Vec::new(),
            silent_batches: 0,
            silent: HashSet::new(),
        })
    }

    /// Reads the next batch of `pass` at `now` and applies it. Whether there
    /// is another. It tells the sessions whose watches are all read by then,
    /// and with the last batch all that have news.
    pub(super) async fn poll_batch(&self, reader: &mut Reader, pass: &mut Pass, now: u64) -> bool {
        let host = reader.host().to_owned();
        let mut reads = Reads::default();
        if let Some(plan) = pass.rest.pop_front() {
            let asked: Vec<RepoId> = plan.repos().cloned().collect();
            read_into(reader, plan, now, &mut reads).await;
            match reads.out_of_reach.take() {
                None => {
                    pass.silent_batches = 0;
                    pass.silent.clear();
                }
                Some(error) => {
                    pass.silent_batches += 1;
                    pass.silent.extend(asked);
                    let none_left = pass
                        .rest
                        .iter()
                        .flat_map(FetchPlan::repos)
                        .all(|repo| pass.silent.contains(repo));
                    if none_left || pass.silent_batches >= SILENT_READS {
                        for plan in pass.rest.drain(..) {
                            reads.fail(&host, &plan, &error);
                        }
                    }
                }
            }
            let plan = FetchPlan {
                details: self.moved(pass, &reads),
                ..FetchPlan::default()
            };
            read_into(reader, plan, now, &mut reads).await;
        }
        let Applied { told, all_merged } = self.update(|state| self.apply(state, &reads, now));
        for told in told {
            if !pass.told.iter().any(|kept| kept.session == told.session) {
                pass.told.push(told);
            }
        }
        let more = !pass.rest.is_empty() && reader.paused(now).is_none();
        let told = if more {
            self.all_read(pass)
        } else {
            std::mem::take(&mut pass.told)
        };
        self.tell(Applied { told, all_merged });
        more
    }

    /// Takes from `pass` the sessions with news of which it reads no watched
    /// pull request any more.
    fn all_read(&self, pass: &mut Pass) -> Vec<Told> {
        let to_come: HashSet<&PrId> = pass
            .rest
            .iter()
            .flat_map(|plan| plan.links.iter().chain(&plan.details))
            .collect();
        let state = self.state();
        let waits = |told: &Told| {
            let Some(entry) = state.sessions.get(&told.session) else {
                return false;
            };
            let mut links = entry.record.links().iter();
            links.any(|link| link.watch.is_some() && to_come.contains(&link.pr))
        };
        let (later, now) = std::mem::take(&mut pass.told).into_iter().partition(waits);
        pass.told = later;
        now
    }

    /// Those of `reads` whose summary says that their detail, which `pass`
    /// wants, moved.
    fn moved(&self, pass: &Pass, reads: &Reads) -> Vec<PrId> {
        // The PR a shown branch's lookup found wants its detail as a
        // shown PR does, though the planner may not have known it.
        let shown: HashSet<&PrId> = pass
            .shown_branches
            .iter()
            .filter_map(|branch| match reads.branches.get(branch)? {
                Ok(Found::Pr(summary)) => Some(&summary.id),
                Ok(Found::None | Found::OnlyForks(_)) | Err(_) => None,
            })
            .collect();
        let to_come: HashSet<&PrId> = pass.rest.iter().flat_map(|plan| &plan.details).collect();
        let state = self.state();
        let mut moved: Vec<PrId> = reads
            .prs
            .iter()
            .filter(|(pr, _)| pass.wants_detail.contains(*pr) || shown.contains(pr))
            .filter(|(pr, _)| !to_come.contains(pr))
            .filter_map(|(pr, read)| match read {
                Read::Summary(summary)
                    if due::moved_since_detail(state.snapshots.get(pr), summary) =>
                {
                    Some(pr.clone())
                }
                Read::Summary(_) | Read::Detail(_) | Read::Refused(_) | Read::Failed(_) => None,
            })
            .collect();
        moved.sort_by(due::by_number);
        moved
    }

    /// Reads `pr` in full, asked for at `now`, in its host's line and through
    /// its budget guard: a watch's baseline, or a client's show. What it
    /// reads, or why it could not, is kept as [`Self::keep_unjudged`] keeps it.
    pub(super) async fn read_detail(
        self: &Arc<Self>,
        pr: &PrId,
        now: u64,
    ) -> Result<Detailed, DetailError> {
        let failed = |why| Err(DetailError::Failed(ReadError::Failed(why)));
        let host = &pr.repo.host;
        let Some(answer) = self.ask(host, Want::Detail(pr.clone()), now).await else {
            return failed(format!("rho stopped before it read {pr}"));
        };
        match answer.reads.prs.get(pr) {
            Some(Read::Detail(detail)) => Ok(Detailed {
                detail: PrDetail::clone(detail),
                at: answer.at,
            }),
            Some(Read::Refused(why)) => Err(DetailError::Refused(why.clone())),
            Some(Read::Failed(error)) => Err(DetailError::Failed(error.clone())),
            Some(Read::Summary(_)) | None => match answer.paused {
                Some(budget) => Err(DetailError::Paused(budget)),
                None => failed(format!("GitHub's answer left out {pr}")),
            },
        }
    }

    /// Looks the branch of `checkout` up, asked for at `now`, with the detail
    /// of the PR its last lookup found, and the detail of a PR it finds
    /// anew: a client's show of a session's branch, which `read`
    /// made due. Returns the detail it read of the PR the lookup found; what
    /// it could not read is kept as trouble, and a paused host reads nothing.
    /// [`NoAnswer`] is about this lookup alone, not what an earlier one kept.
    ///
    /// A `checkout` with a commit drops it when its host's adapter goes by
    /// branch. It is then read only if that branch is due for `read` too,
    /// as it may have been looked up already.
    pub(super) async fn read_branch(
        self: &Arc<Self>,
        checkout: &mut Checkout,
        read: ShowRead,
        now: u64,
    ) -> Result<LookedUp, NoAnswer> {
        let nothing = LookedUp {
            found: None,
            detail: None,
            at: now,
        };
        let Some(branch) = checkout.branch() else {
            return Ok(nothing);
        };
        let host = branch.repo.host.clone();
        let want = Want::Branch(checkout.clone(), read);
        let answer = self.ask(&host, want, now).await.ok_or(NoAnswer)?;
        if answer.by_branch {
            checkout.go_by_branch(&host);
        }
        let Some(branch) = checkout.branch() else {
            return Ok(nothing);
        };
        let found = match answer.reads.branches.get(branch) {
            Some(Ok(Found::Pr(summary))) => Some(summary),
            Some(Ok(Found::None | Found::OnlyForks(_)) | Err(Trouble::Refused(_))) => None,
            Some(Err(Trouble::Failed(error))) => {
                error.definite().ok_or(NoAnswer)?;
                None
            }
            None if answer.paused.is_some() => return Err(NoAnswer),
            // It was not due.
            None => None,
        };
        let detail = found.and_then(|pr| match answer.reads.prs.get(&pr.id) {
            Some(Read::Detail(detail)) => Some(Detailed {
                detail: PrDetail::clone(detail),
                at: answer.at,
            }),
            Some(Read::Summary(_) | Read::Refused(_) | Read::Failed(_)) | None => None,
        });
        Ok(LookedUp {
            found: found.map(|pr| PrSummary::clone(pr)),
            detail,
            at: answer.at,
        })
    }

    /// Keeps what a read outside a tick learned. A tick tells a watch's
    /// news by comparing the summary it reads with the last detail; a
    /// detail read here was never evaluated against the PR's watches, and
    /// kept as that detail, it would hide what changed since. So a watched
    /// PR's detail is kept apart, for shows to answer with (see
    /// [`super::service::Snapshot::newest_detail`]), and no read of a
    /// watched PR here is counted as asked, a failed one included: the next
    /// tick due for the watch still reads the PR and evaluates it, however
    /// often clients read it. A failure is kept as trouble for the client,
    /// with when it failed apart from the tick's ask: a cached show retries
    /// it only once the shown cadence allows since then (see
    /// [`due::show_reads`]), so at most once per show a client sends at its
    /// cadence. Only the host's task calls it, so a tick cannot read in
    /// between. `reads` is as it was afterwards.
    pub(super) fn keep_unjudged(&self, reads: &mut Reads, now: u64) {
        self.update(|state| {
            let (watched, others) = std::mem::take(&mut reads.prs)
                .into_iter()
                .partition(|(pr, _)| state.watched(pr));
            reads.prs = others;
            keep(state, reads, now);
            for (pr, read) in &watched {
                let snapshot = state.snapshots.entry(pr.clone()).or_default();
                match read {
                    Read::Summary(summary) => {
                        snapshot.saw_summary(PrSummary::clone(summary), now);
                    }
                    Read::Detail(detail) => snapshot.saw_unjudged(PrDetail::clone(detail), now),
                    Read::Refused(why) => snapshot.show_failed(Trouble::Refused(why.clone()), now),
                    Read::Failed(error) => {
                        snapshot.show_failed(Trouble::Failed(error.clone()), now);
                    }
                }
            }
            reads.prs.extend::<HashMap<_, _>>(watched);
        });
    }

    /// Keeps what a batch of a tick read in `state`, evaluates every watch against
    /// it, queues and saves each session's news, and keeps how each linked
    /// pull request stands as the newest read of it says, a read outside a
    /// tick included. Returns what to tell.
    fn apply(&self, state: &mut State, reads: &Reads, now: u64) -> Applied {
        keep(state, reads, now);
        let merged_on_branch = link_branch_pull_requests(state, reads, now);
        let shown = due::shown(state, now);
        let kept: HashSet<BranchId> = state
            .interest
            .sessions()
            .flat_map(|(_, looked)| looked.looked_up())
            .filter_map(|(_, checkout)| state.kept(checkout).cloned())
            .collect();
        let State {
            sessions,
            snapshots,
            interest,
            branches,
            default_branches: _,
        } = state;
        let mut applied = Applied::default();
        for (session, entry) in sessions.iter_mut() {
            let (changed, news) = evaluate(&mut entry.record, &reads.prs, now);
            let has_news = !news.is_empty();
            for item in news {
                entry
                    .record
                    .queue_news(item, NEWS_PER_SESSION, &entry.in_flight);
            }
            let standing = entry.record.keep_standing(|pr| {
                let snapshot = snapshots.get(pr)?;
                let summary = snapshot.summary.as_ref()?;
                Some((Stood::from(summary.state), snapshot.read_at?))
            });
            let named = entry.record.keep_urls(|pr| {
                let summary = snapshots.get(pr)?.summary.as_ref()?;
                Some(summary.url.as_str())
            });
            let linked_merged = merged_on_branch.get(session).copied();
            if changed || has_news || standing.changed || named || linked_merged.is_some() {
                // A failed save is logged; the news stays queued in memory.
                let _ = self.save(session, &entry.record);
            }
            // A merge this tick read is as of now; one found already
            // merged, as of when it merged.
            let merged_at = if standing.found_merge {
                Some(now)
            } else {
                linked_merged
            };
            if let Some(at) = merged_at {
                if entry.record.all_merged() {
                    applied.all_merged.push(AllMerged {
                        session: session.clone(),
                        at,
                    });
                }
            }
            if has_news {
                applied.told.push(Told {
                    session: session.clone(),
                    notify: Arc::clone(&entry.notify),
                });
            }
        }
        // Forget the sessions that only ever asked for news, the branches
        // no session has checked out as far as is known, or keeps the PR of,
        // what no session links and no lookup found, and the details no
        // session watches and no client shows.
        sessions.retain(|_, entry| !entry.disposable());
        branches.retain(|branch, _| {
            kept.contains(branch)
                || interest.sessions().any(|(_, looked)| {
                    let mut own = looked.looked_up().into_iter();
                    own.any(|(_, own)| own.branch().is_some_and(|own| own.is_or_becomes(branch)))
                })
        });
        let found: HashSet<&PrId> = branches
            .values()
            .filter_map(|read| match &read.found {
                Some(Found::Pr(summary)) => Some(&summary.id),
                Some(Found::None | Found::OnlyForks(_)) | None => None,
            })
            .collect();
        // Each linked PR, and whether any session watches it.
        let mut linked: HashMap<&PrId, bool> = HashMap::new();
        for link in sessions.values().flat_map(|entry| entry.record.links()) {
            *linked.entry(&link.pr).or_default() |= link.watch.is_some();
        }
        snapshots.retain(|pr, snapshot| {
            let watched = linked.get(pr).copied();
            if watched.is_none() && !found.contains(pr) {
                return false;
            }
            if watched != Some(true) && !shown.contains(pr) {
                snapshot.forget_details();
            }
            true
        });
        applied
    }
}

/// Links to each session in a worktree of its own ([`Worktree::Own`]), or a
/// folder of them, the pull request a lookup of its branch in `reads`, a
/// tick's batch, found at `now`, as [`LinkOrigin::Branch`]: one open, or one merged that opened after the
/// daemon added the worktree, which is the session's own work whose merge
/// no read saw coming, as when no client listed the session while it was
/// open. Its merge then settles the session as any link's does (see
/// [`SessionRecord::all_merged`]), also once the worktree is gone and its
/// branch no longer looked up. A session in a shared checkout gets none:
/// another session's, or a person's, branch may be checked out there for a
/// while, nor does one whose workspace holds repositories
/// ([`Checkout::Repos`]) and isn't its own: every session there shares them,
/// so their pull requests are shown and only the agent's link tool or a
/// person links one. Only this batch's own lookup counts, which runs only
/// while a client lists or shows the session: an older one, or one shared with a
/// session listed since, may show open a pull request that has merged. A
/// merged pull request that opened before the worktree, as an old branch
/// checked out again, is not the session's work, nor one closed without
/// merging, nor a default branch's. The same tick's
/// [`SessionRecord::keep_standing`] keeps an open link as open, which saves
/// the record. Returns the sessions given a link already merged, each with
/// when it merged (unix milliseconds; `now` when the answer did not say),
/// whose record the caller saves and whose merge counts as one found, as of
/// then: a person who put the session back since keeps it so.
fn link_branch_pull_requests(
    state: &mut State,
    reads: &Reads,
    now: u64,
) -> HashMap<SessionId, u64> {
    let found: Vec<(SessionId, BranchPr)> = state
        .interest
        .sessions()
        // One whose last look was cut short may have moved on from it.
        .filter(|(_, interest)| !interest.cut_short())
        .flat_map(|(session, interest)| {
            let each = interest.looked_up().into_iter();
            each.map(move |(_, checkout)| (session, checkout))
        })
        .filter_map(|(session, checkout)| {
            let Checkout::Branch {
                branch,
                worktree: Worktree::Own { added_at },
                ..
            } = checkout
            else {
                return None;
            };
            let Ok(Found::Pr(summary)) = reads.branches.get(branch)? else {
                return None;
            };
            let found = own_branch_pr(state, branch, summary, *added_at, now)?;
            Some((session.clone(), found))
        })
        .collect();
    // The last merge, of a session with several branches.
    let mut linked_merged: HashMap<SessionId, u64> = HashMap::new();
    for (session, found) in found {
        let record = &mut state.entry(&session).record;
        if let Some(at) = found.link(record, now) {
            let last = linked_merged.entry(session).or_default();
            *last = at.max(*last);
        }
    }
    linked_merged
}

/// The pull request of the branch of a session's own worktree, added at
/// `added_at` (unix seconds), as the lookup of `branch` at `now` found
/// `summary`; `None` when it is not the session's own.
fn own_branch_pr(
    state: &State,
    branch: &BranchId,
    summary: &PrSummary,
    added_at: u64,
    now: u64,
) -> Option<BranchPr> {
    if state.is_default(branch) {
        return None;
    }
    let stood = match Stood::from(summary.state) {
        Stood::Open => BranchStood::Open,
        Stood::Merged => {
            let added_at = i64::try_from(added_at).unwrap_or(i64::MAX);
            if summary.opened_at.is_none_or(|opened| opened < added_at) {
                return None;
            }
            let at = summary.merged_at.and_then(|at| u64::try_from(at).ok());
            BranchStood::Merged {
                at: at.map_or(now, |at| at.saturating_mul(1000)),
            }
        }
        Stood::Closed => return None,
    };
    Some(BranchPr {
        pr: summary.id.clone(),
        url: summary.url.clone(),
        stood,
    })
}

/// A pull request a branch's lookup found that [`own_branch_pr`] says is
/// the session's own.
struct BranchPr {
    pr: PrId,
    url: String,
    stood: BranchStood,
}

/// How a [`BranchPr`] stood.
enum BranchStood {
    Open,
    /// Merged at `at`, in unix milliseconds.
    Merged {
        at: u64,
    },
}

impl BranchPr {
    /// Links it to the session `record` keeps, as of `now` (unix
    /// milliseconds), as [`LinkOrigin::Branch`]. Returns when it merged
    /// when it is newly linked already merged, which the caller saves and
    /// counts as a merge found.
    fn link(self, record: &mut SessionRecord, now: u64) -> Option<u64> {
        let Self { pr, url, stood } = self;
        match stood {
            BranchStood::Open => {
                record.link(pr, url, LinkOrigin::Branch, now / 1000);
                None
            }
            BranchStood::Merged { at } => {
                record.link_merged_branch(pr, url, now / 1000).then_some(at)
            }
        }
    }
}

impl Shared {
    /// Looks the branch of `checkout`, a session's own worktree added at
    /// `added_at` (unix seconds), up at `now`, and links the pull request it
    /// finds to `session` as a tick's lookup would
    /// ([`link_branch_pull_requests`]), saving the record when that linked one: as a session-control turn
    /// ends, so a pull request the turn opened counts before the session is
    /// marked done again, though no client lists it. One found open is kept
    /// as read open, so its merge settles the session even when no tick
    /// reads it open first. [`NoAnswer`] when the branch may have one the
    /// forge didn't tell of.
    pub(super) async fn look_up_own_branch(
        self: &Arc<Self>,
        session: &SessionId,
        mut checkout: Checkout,
        added_at: u64,
        now: u64,
    ) -> Result<(), NoAnswer> {
        let looked = self
            .read_branch(&mut checkout, ShowRead::Fresh, now)
            .await?;
        // Not from the state: a later batch may have failed since.
        let (Some(branch), Some(found)) = (checkout.branch(), &looked.found) else {
            return Ok(());
        };
        let now = looked.at;
        self.update(|state| {
            let Some(found) = own_branch_pr(state, branch, found, added_at, now) else {
                return;
            };
            let BranchPr { pr, url, stood } = found;
            let record = &mut state.entry(session).record;
            let linked = match stood {
                BranchStood::Open => record.link_open_branch(pr, url, now / 1000),
                BranchStood::Merged { .. } => record.link_merged_branch(pr, url, now / 1000),
            };
            if linked {
                // A failed save is logged; the link stays in memory.
                let _ = self.save(session, record);
            }
        });
        Ok(())
    }
}

/// Evaluates each watch of `record` that this tick read, and ends those
/// that ended: their link stays. Returns whether any watch changed, and
/// the news to queue, in link order.
fn evaluate(
    record: &mut SessionRecord,
    reads: &HashMap<PrId, Read>,
    now: u64,
) -> (bool, Vec<News>) {
    let watched: Vec<PrId> = record.watching().map(|(link, _)| link.pr.clone()).collect();
    let mut changed = false;
    let mut news = Vec::new();
    for pr in watched {
        let Some(read) = reads.get(&pr) else {
            continue;
        };
        let Some(link) = record.link_mut(&pr) else {
            continue;
        };
        let Some(watch) = link.watch.as_ref() else {
            continue;
        };
        let Report { changes, next, end } = match read {
            // Nothing changed since its last detail.
            Read::Summary(_) => continue,
            Read::Detail(detail) => watch::evaluate(watch, detail, now),
            Read::Refused(why) => watch::refused_read(watch, why),
            Read::Failed(error) => watch::failed_read(watch, error),
        };
        changed |= end.is_some() || link.watch.as_ref() != Some(&next);
        let head = next.head_oid.clone();
        let seen = next.seen.clone();
        link.watch = if end.is_some() { None } else { Some(next) };
        if !changes.is_empty() || end.is_some() {
            // A pull request that changes several repositories has new
            // commits when any of its heads moved, `seen` says.
            let moved = |told: &Option<String>, now: &Option<String>| matches!((told, now), (Some(told), Some(now)) if told != now);
            let head_moved = moved(&link.told_head, &head);
            let seen_moved = moved(&link.told_seen, &seen);
            link.told_head = head.clone().or(link.told_head.take());
            link.told_seen = seen.or(link.told_seen.take());
            let checks = match read {
                Read::Detail(detail) => Some(CheckTally::of(detail)),
                Read::Summary(_) | Read::Refused(_) | Read::Failed(_) => None,
            };
            news.push(News {
                // Set when queued.
                seq: 0,
                pr,
                url: link.url.clone(),
                head,
                changes,
                end,
                at: now,
                pushed: head_moved || seen_moved,
                pushed_elsewhere: seen_moved && !head_moved,
                checks,
            });
        }
    }
    (changed, news)
}

#[cfg(test)]
#[path = "poller_tests.rs"]
mod tests;
