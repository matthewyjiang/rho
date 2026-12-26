//! The poller: one pass over what is due ([`Shared::tick`]), the reads a
//! watch's baseline and a client's show make themselves
//! ([`Shared::read_detail`], [`Shared::read_branch`]). All of them go
//! through the one door to the forges ([`super::reader::Reader`]), one
//! read at a time on each host.
//!
//! A tick reads each host, apart from the others, once for what [`due`] says is due: branch
//! lookups, cheap summaries, and the full detail of those that need it. A
//! watched or shown PR whose summary shows it changed since its last detail,
//! the PR a shown branch's lookup found included, gets its detail in a
//! second query. Every watch is then evaluated against what was read
//! of its host, and only then are sessions told, so one wake carries all of
//! a session's news from the host.
//!
//! With no client asking, a PR linked and not watched is still read, at
//! [`LINKED_POLL`], until a read finds it merged or closed: the session
//! whose linked pull requests have all merged is told to the daemon, which
//! marks it done. The pull request of the branch a session's own worktree
//! has counts once a lookup finds it open, or finds it merged and opened
//! after the worktree was added: the tick links it
//! ([`link_branch_pull_requests`]).

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use futures_util::future::join_all;
use rho_sdk::SessionId;

use super::{
    checkout::{Checkout, Worktree},
    due::{self, Due, ShowOf},
    gh::ReadError,
    model::{BranchId, Budget, FetchPlan, Found, PrDetail, PrId},
    reads::{keep, read_into, Read, Reads},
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
/// 12 more for each further 100, which `reads::read_into` logs. A new link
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

/// A lookup the forge gave no answer to, which the next try may get: its
/// host is paused, or the read failed for no [`ReadError::definite`] cause.
#[derive(Debug)]
pub(super) struct NoAnswer;

impl Shared {
    /// One poll pass at `now` (unix milliseconds); see the module docs. Each
    /// host is read, and what it answered applied, on its own, so one that
    /// hangs holds up no other.
    pub(super) async fn tick(&self, now: u64) {
        let hosts: Vec<String> = due::due(&self.state(), now).into_keys().collect();
        // What reads outside a tick left to tell, and what no one asks for
        // any more: neither waits on a host.
        let applied = self.update(|state| self.apply(state, None, &Reads::default(), now));
        self.tell(applied);
        join_all(hosts.iter().map(|host| self.tick_host(host, now))).await;
    }

    /// Reads what is due of `host`, applies it and tells what it found.
    async fn tick_host(&self, host: &str, now: u64) {
        let Some(mut reader) = self.readers.tick_turn(host).await else {
            return;
        };
        if reader.paused(now).is_some() {
            return;
        }
        // Asked only now: a read this one waited on may have answered it.
        let Some(mut due) = due::due(&self.state(), now).remove(host) else {
            return;
        };
        let mut reads = Reads::default();
        if due.plan.goes_by_commit() {
            match reader.goes_by_branch().await {
                Ok(false) => {}
                // Planned again before anything is asked: the branches are
                // looked up by name, each once and only if that is due.
                Ok(true) => {
                    let by_branch = self.update(|state| {
                        state.interest.go_by_branch(host);
                        due::due(state, now).remove(host)
                    });
                    let Some(by_branch) = by_branch else {
                        return;
                    };
                    due = by_branch;
                }
                // The read would ask `describe` again, and may hang on it.
                Err(error) => {
                    reads.fail(host, &due.plan, &error);
                    due = Due::default();
                }
            }
        }
        let Due {
            plan,
            mut wants_detail,
            shown_branches,
        } = due;
        read_into(&mut reader, plan, now, &mut reads).await;
        // The PR a shown branch's lookup found wants its detail as a
        // shown PR does, though the planner may not have known it.
        wants_detail.extend(shown_branches.iter().filter_map(|branch| {
            match reads.branches.get(branch)? {
                Ok(Found::Pr(summary)) => Some(summary.id.clone()),
                Ok(Found::None | Found::OnlyForks(_)) | Err(_) => None,
            }
        }));
        let moved = {
            let state = self.state();
            let mut moved: Vec<PrId> = reads
                .prs
                .iter()
                .filter(|(pr, _)| wants_detail.contains(*pr))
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
        };
        let plan = FetchPlan {
            details: moved,
            ..FetchPlan::default()
        };
        read_into(&mut reader, plan, now, &mut reads).await;
        // Applied before `reader` is released, so a show's read that waited
        // on it lands after, and this tick's older reads never overwrite it.
        let applied = self.update(|state| self.apply(state, Some(host), &reads, now));
        drop(reader);
        self.tell(applied);
    }

    /// Reads `pr` in full at `now`, in the same turns and budget guard
    /// as a tick: a watch's baseline, or a client's show. What it reads, or
    /// why it could not, is kept as [`Self::keep_unjudged`] keeps it.
    pub(super) async fn read_detail(&self, pr: &PrId, now: u64) -> Result<PrDetail, DetailError> {
        let mut reader = self.readers.turn(&pr.repo.host).await;
        if let Some(budget) = reader.paused(now) {
            return Err(DetailError::Paused(budget));
        }
        let plan = FetchPlan {
            details: vec![pr.clone()],
            ..FetchPlan::default()
        };
        let mut reads = Reads::default();
        read_into(&mut reader, plan, now, &mut reads).await;
        let detail = match reads.prs.get(pr) {
            Some(Read::Detail(detail)) => Ok(PrDetail::clone(detail)),
            Some(Read::Refused(why)) => Err(DetailError::Refused(why.clone())),
            Some(Read::Failed(error)) => Err(DetailError::Failed(error.clone())),
            Some(Read::Summary(_)) | None => Err(DetailError::Failed(ReadError::Failed(format!(
                "GitHub's answer left out {pr}"
            )))),
        };
        self.keep_unjudged(reads, now);
        drop(reader);
        detail
    }

    /// Looks the branch of `checkout` up at `now`, with the detail of the PR
    /// its last lookup found, in one query, and the detail of a PR it finds
    /// anew in a second: a client's show of a session's branch, which `read`
    /// made due. Returns the detail it read of the PR the lookup found; what
    /// it could not read is kept as trouble, and a paused host reads nothing.
    /// [`NoAnswer`] is about this lookup alone, not what an earlier one kept.
    ///
    /// A `checkout` with a commit drops it when its host's adapter goes by
    /// branch. It is then read only if that branch is due for `read` too,
    /// as it may have been looked up already.
    pub(super) async fn read_branch(
        &self,
        checkout: &mut Checkout,
        read: ShowRead,
        now: u64,
    ) -> Result<Option<Detailed>, NoAnswer> {
        let Some(branch) = checkout.branch() else {
            return Ok(None);
        };
        let mut reader = self.readers.turn(&branch.repo.host).await;
        if reader.paused(now).is_some() {
            return Err(NoAnswer);
        }
        if checkout.by_commit_on().is_some() {
            match reader.goes_by_branch().await {
                Ok(false) => {}
                Ok(true) => {
                    checkout.go_by_branch(reader.host());
                    let due = checkout.branch().is_some_and(|branch| {
                        due::show_reads(&self.state(), ShowOf::Branch(branch), read, now)
                    });
                    if !due {
                        return Ok(None);
                    }
                }
                Err(error) => {
                    let plan = FetchPlan {
                        branches: checkout.branch().into_iter().cloned().collect(),
                        ..FetchPlan::default()
                    };
                    let mut reads = Reads::default();
                    reads.fail(reader.host(), &plan, &error);
                    self.keep_unjudged(reads, now);
                    return error.definite().map(|_| None).ok_or(NoAnswer);
                }
            }
        }
        let Some(branch) = checkout.branch() else {
            return Ok(None);
        };
        let known = self.state().found(branch).cloned();
        let plan = FetchPlan {
            branches: vec![branch.clone()],
            links: Vec::new(),
            details: known.iter().cloned().collect(),
        };
        let mut reads = Reads::default();
        read_into(&mut reader, plan, now, &mut reads).await;
        let (found, answered) = match reads.branches.get(branch) {
            Some(Ok(Found::Pr(summary))) => (Some(summary.id.clone()), true),
            Some(Ok(Found::None | Found::OnlyForks(_)) | Err(Trouble::Refused(_))) => (None, true),
            Some(Err(Trouble::Failed(error))) => (None, error.definite().is_some()),
            None => (None, false),
        };
        if let Some(pr) = found.as_ref().filter(|pr| Some(*pr) != known.as_ref()) {
            let plan = FetchPlan {
                details: vec![pr.clone()],
                ..FetchPlan::default()
            };
            read_into(&mut reader, plan, now, &mut reads).await;
        }
        let detail = found.and_then(|pr| match reads.prs.get(&pr) {
            Some(Read::Detail(detail)) => Some(Detailed {
                detail: PrDetail::clone(detail),
                at: now,
            }),
            Some(Read::Summary(_) | Read::Refused(_) | Read::Failed(_)) | None => None,
        });
        self.keep_unjudged(reads, now);
        drop(reader);
        if answered {
            Ok(detail)
        } else {
            Err(NoAnswer)
        }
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
    /// cadence. Call it holding `reader`, so a tick cannot read in between.
    fn keep_unjudged(&self, mut reads: Reads, now: u64) {
        self.update(|state| {
            let watched: Vec<PrId> = reads
                .prs
                .keys()
                .filter(|pr| state.watched(pr))
                .cloned()
                .collect();
            for pr in watched {
                let Some(read) = reads.prs.remove(&pr) else {
                    continue;
                };
                let snapshot = state.snapshots.entry(pr).or_default();
                match read {
                    Read::Summary(summary) => snapshot.saw_summary(*summary, now),
                    Read::Detail(detail) => snapshot.saw_unjudged(*detail, now),
                    Read::Refused(why) => snapshot.show_failed(Trouble::Refused(why), now),
                    Read::Failed(error) => snapshot.show_failed(Trouble::Failed(error), now),
                }
            }
            keep(state, &reads, now);
        });
    }

    /// Keeps what a tick read of `host` in `state`, evaluates every watch against
    /// it, queues and saves each session's news, and keeps how each linked
    /// pull request stands as the newest read of it says, a read outside a
    /// tick included. `host` is `None` when it read nothing. Returns what to
    /// tell.
    fn apply(&self, state: &mut State, host: Option<&str>, reads: &Reads, now: u64) -> Applied {
        keep(state, reads, now);
        let merged_on_branch = host.map_or_else(HashMap::new, |host| {
            link_branch_pull_requests(state, host, now)
        });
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
/// folder of them, the pull request a lookup of its branch on `host` at `now`
/// (this tick's) found, as [`LinkOrigin::Branch`]: one open, or one merged that opened after the
/// daemon added the worktree, which is the session's own work whose merge
/// no read saw coming, as when no client listed the session while it was
/// open. Its merge then settles the session as any link's does (see
/// [`SessionRecord::all_merged`]), also once the worktree is gone and its
/// branch no longer looked up. A session in a shared checkout gets none:
/// another session's, or a person's, branch may be checked out there for a
/// while, nor does one whose workspace holds repositories
/// ([`Checkout::Repos`]) and isn't its own: every session there shares them,
/// so their pull requests are shown and only the agent's link tool or a
/// person links one. Only this tick's own lookup counts, which runs only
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
fn link_branch_pull_requests(state: &mut State, host: &str, now: u64) -> HashMap<SessionId, u64> {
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
            if branch.repo.host != host {
                return None;
            }
            let found = own_branch_pr(state, branch, *added_at, now)?;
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
/// `added_at` (unix seconds), that the lookup of `branch` at `now` found
/// for [`link_branch_pull_requests`] to link; `None` when it found none
/// that is the session's own, or when its last lookup was not at `now`.
fn own_branch_pr(state: &State, branch: &BranchId, added_at: u64, now: u64) -> Option<BranchPr> {
    let read = state.branches.get(branch)?;
    if read.asked_at != Some(now) || read.trouble.is_some() || state.is_default(branch) {
        return None;
    }
    let Some(Found::Pr(summary)) = &read.found else {
        return None;
    };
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
        &self,
        session: &SessionId,
        mut checkout: Checkout,
        added_at: u64,
        now: u64,
    ) -> Result<(), NoAnswer> {
        self.read_branch(&mut checkout, ShowRead::Fresh, now)
            .await?;
        let Some(branch) = checkout.branch() else {
            return Ok(());
        };
        self.update(|state| {
            let Some(found) = own_branch_pr(state, branch, added_at, now) else {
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
