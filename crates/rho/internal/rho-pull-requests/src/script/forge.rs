//! [`ScriptForge`]: reads, acts and says how it is through an adapter.

use std::{
    collections::{HashSet, VecDeque},
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use futures_util::{stream::FuturesUnordered, StreamExt as _};
use rho_protocol::{
    forge_adapter::{
        read_acted, read_branch, read_description, read_detail, read_diff, read_resolved,
        read_status, read_summary, ActRequest, Action, BranchRequest, CommitId, HostRequest,
        MergeMethod, PullRequestRequest, Repo, ResolveRequest, Status, Summary,
    },
    methods::{ForgePullRequestAction, PullRequestActionKind, PullRequestMergeMethod},
};
use tokio::time::Instant;

use super::{
    answer::{self, About, Offers},
    call::{CallFailed, FailedAs, Ready, Source, Verb},
    custom,
    host::HostScript,
};
use crate::{
    due::Reading,
    forge::{Forge, ForgeListing},
    forges::{AdapterConfig, ForgeProgram},
    gh::ReadError,
    gh_query,
    interest::SHOWN_POLL,
    model::{Batch, BranchId, FetchPlan, Found, Head, PrDetail, PrId, PrState, PrSummary, RepoId},
    patch::Changes,
};
use rho_host_process::user_login::UserLogin;

/// How many calls of one adapter a read runs at once.
///
/// Receipt (2026-12-21, a Python adapter on a local Gitea 28.5.0, 24 cores):
/// 100 summaries took 19.3 s one at a time, 4.5 s at 4, 2.3 s at 8 and 2.3 s
/// at 16, where the slowest call went from 0.4 s to 1.0 s; 25 details took
/// 4.1 s, 1.1 s, 1.0 s and 1.1 s.
pub(super) const CALLS_AT_ONCE: usize = 8;

/// A call that failed after at least this long may have waited for a forge
/// that is out of reach. One that failed sooner costs a read little: at this
/// long each, a read of [`super::super::gh_query::SUMMARIES_PER_QUERY`] pull
/// requests ends in 13 rounds, 65 s, about one call's deadline.
///
/// Receipt (2026-12-22): on a Gitea on this machine the slowest of
/// [`CALLS_AT_ONCE`] calls took 0.4 s. The documented adapter gives an
/// unreachable forge 30 s.
pub(crate) const SLOW_FAILURE: Duration = Duration::from_secs(5);

/// How long rho believes what an adapter's `describe` said. Listing the
/// forges asks it anew, and so does an edit of its entry.
pub(super) const DESCRIBED_FOR: Duration = Duration::from_secs(10 * 60);

/// How long a failed `describe` answers for the next references. Chosen: the
/// time between reads of a pull request on screen, so an adapter that works
/// again claims its references about when its pull requests show again.
const FAILED_FOR: Duration = SHOWN_POLL;

/// The forge of a host whose entry has a `command`: it runs that adapter
/// once for each branch, summary and detail a read asks.
pub(crate) struct ScriptForge {
    source: Source,
    described: Mutex<Described>,
    /// See [`Self::went_by_commit`].
    went_by_commit: Option<bool>,
}

/// What `describe` last did, and when.
#[derive(Default)]
struct Described {
    /// Its last answer.
    last: Option<(Instant, Arc<Offers>)>,
    /// Why a reference got no answer since then.
    failed: Option<(Instant, CallFailed)>,
}

/// Whether an adapter claims a reference.
pub(crate) enum Claim {
    Yes,
    No,
    /// It has never said what it claims, and this is why it didn't now.
    Unsaid(CallFailed),
}

/// How an adapter is, for `rho/forge/list`.
pub(crate) struct Look {
    /// Where its program is, once found.
    pub(crate) program: Option<PathBuf>,
    pub(crate) offers: Option<Arc<Offers>>,
    /// What `status` said; `None` from an adapter without one.
    pub(crate) status: Result<Option<Status>, CallFailed>,
}

/// One call a read makes.
#[derive(Clone, Copy)]
enum Ask<'a> {
    Branch(&'a BranchId),
    Summary(&'a PrId),
    Detail(&'a PrId),
}

/// What one [`Ask`] found.
enum Answered {
    Branch(BranchId, Result<Found, CallFailed>),
    Summary(PrId, Result<PrSummary, CallFailed>),
    Detail(PrId, Result<Box<PrDetail>, CallFailed>),
}

impl ScriptForge {
    /// The adapter `config` names, for `host`, run with what `login` gives.
    pub(crate) fn new(host: String, config: AdapterConfig, login: Arc<UserLogin>) -> Self {
        Self {
            source: Source::program(host, config, login),
            described: Mutex::default(),
            went_by_commit: None,
        }
    }

    /// The forge `script` connects. What it can do is in its file, so nothing
    /// needs to run to know it.
    pub(crate) fn scripted(script: Arc<HostScript>, login: Arc<UserLogin>) -> Self {
        let offers = Arc::clone(&script.offers);
        Self {
            source: Source::script(script, login),
            described: Mutex::new(Described {
                last: Some((Instant::now(), offers)),
                failed: None,
            }),
            went_by_commit: None,
        }
    }

    /// This one, in place of `before`, whose host's entry was edited
    /// ([`Self::went_by_commit`]).
    pub(crate) fn replacing(self, before: &Self) -> Self {
        Self {
            went_by_commit: before.goes_by_commit().or(before.went_by_commit),
            ..self
        }
    }

    /// How a tick reads its pull requests.
    pub(crate) fn reading(&self) -> Reading {
        match self.source.as_script() {
            Some(_) => Reading::Together,
            None => Reading::OneByOne,
        }
    }

    /// The program as the entry names it.
    pub(crate) fn named(&self) -> &ForgeProgram {
        self.source.named()
    }

    /// How it is now: asks `describe`, whatever it said before, and
    /// `status` when it has one. A script's program is looked for only where
    /// `listing` says: most people have none of those the built-in ones run,
    /// and each would ask the login shell anew.
    pub(crate) async fn look(&self, listing: &ForgeListing<'_>) -> Look {
        let ready = match self.source.as_script() {
            Some(_) => self.source.ready_with(listing.environment, listing.origin),
            None => self.source.ready().await,
        };
        let ready = match ready {
            Ok(ready) => ready,
            Err(failed) => {
                return Look {
                    program: None,
                    offers: self
                        .source
                        .as_script()
                        .map(|script| Arc::clone(&script.offers)),
                    status: Err(failed),
                }
            }
        };
        let program = Some(ready.program.clone());
        let offers = match self.describe(&ready).await {
            Ok(offers) => offers,
            Err(failed) => {
                return Look {
                    program,
                    offers: None,
                    status: Err(failed),
                }
            }
        };
        let status = if offers.status {
            let request = HostRequest::new(self.source.host());
            let asked = ready.ask(Verb::Status, "", &request, read_status);
            asked.await.map(Some)
        } else {
            Ok(None)
        };
        Look {
            program,
            offers: Some(offers),
            status,
        }
    }

    /// Does `action` to `pr`. A merge, or a pinned custom action, reads the
    /// summary again first, and is refused when the head is no longer the
    /// commit the person saw (and a custom action when the pull request's
    /// state no longer offers it); the
    /// adapter then passes that commit to its forge, which refuses a push
    /// that came since. For a pull request that changes several
    /// repositories, its heads there must still be the ones the person saw,
    /// as the action's `seen` says ([`crate::model::ChangeKey::seen`]),
    /// and the adapter gets each repository's.
    pub(crate) async fn act(
        &self,
        pr: &PrId,
        action: ForgePullRequestAction,
    ) -> Result<(), CallFailed> {
        let refused = |why: String| Err(CallFailed::new(FailedAs::Failed, why));
        let ready = self.source.ready().await?;
        let offers = self.offers(&ready).await?;
        let (kind, action, seen) = match action {
            ForgePullRequestAction::Comment { body } => {
                (PullRequestActionKind::Comment, Action::comment(body), None)
            }
            ForgePullRequestAction::Ready => (PullRequestActionKind::Ready, Action::Ready, None),
            ForgePullRequestAction::Draft => (PullRequestActionKind::Draft, Action::Draft, None),
            ForgePullRequestAction::Merge {
                method,
                head_oid,
                seen,
                ..
            } => {
                let method = match method {
                    PullRequestMergeMethod::Merge => MergeMethod::Merge,
                    PullRequestMergeMethod::Squash => MergeMethod::Squash,
                    PullRequestMergeMethod::Rebase => MergeMethod::Rebase,
                    _ => return refused("rho doesn't know that merge method.".to_owned()),
                };
                let head_oid = CommitId::try_from(head_oid)
                    .map_err(|error| CallFailed::new(FailedAs::Failed, error.to_string()))?;
                (
                    PullRequestActionKind::Merge,
                    Action::merge(method, head_oid),
                    seen,
                )
            }
            ForgePullRequestAction::Custom {
                id, head_oid, seen, ..
            } => {
                let Some(offered) = offers.custom(&id) else {
                    return refused(format!(
                        "The forge adapter for {} doesn't offer that action.",
                        self.source.host()
                    ));
                };
                let head_oid = match (offered.pinned, head_oid) {
                    (false, _) => None,
                    (true, None) => {
                        return refused(
                            "That action needs the head commit you saw, as head_oid.".to_owned(),
                        )
                    }
                    (true, Some(head_oid)) => {
                        Some(CommitId::try_from(head_oid).map_err(|error| {
                            CallFailed::new(FailedAs::Failed, error.to_string())
                        })?)
                    }
                };
                (
                    PullRequestActionKind::Custom,
                    Action::custom(offered.id.clone(), head_oid),
                    seen,
                )
            }
            _ => return refused("rho doesn't know that action.".to_owned()),
        };
        if !offers.actions.contains(&kind) {
            return refused(format!(
                "The forge adapter for {} doesn't do that to pull requests.",
                self.source.host()
            ));
        }
        // What the person saw, read again: a pull request that changes
        // several repositories is acted on at the head of each.
        let fresh = match &action {
            Action::Merge { head_oid, .. } => {
                let (summary, fresh) = self.fresh(&ready, pr, &offers).await?;
                may_merge(&summary, head_oid.as_str(), seen.as_deref()).or_else(refused)?;
                Some(fresh)
            }
            Action::Custom {
                id,
                head_oid: Some(head_oid),
                ..
            } => {
                let (summary, fresh) = self.fresh(&ready, pr, &offers).await?;
                let offered = offers.custom(id.as_str());
                if !offered.is_some_and(|offered| custom::allows(offered, summary.state)) {
                    return refused(format!(
                        "The pull request is {} now, and that action isn't offered for it.",
                        summary.state.word()
                    ));
                }
                may_act_at(&summary, head_oid.as_str(), seen.as_deref(), "try again")
                    .or_else(refused)?;
                Some(fresh)
            }
            _ => None,
        };
        let action = match fresh {
            Some(Summary {
                head_oid: Some(head_oid),
                repos,
                ..
            }) if !repos.is_empty() => action.at_heads(head_oid, repos),
            Some(_) | None => action,
        };
        let request = ActRequest::new(self.source.host(), repo(&pr.repo), pr.number, action);
        let about = pr.to_string();
        ready
            .ask(Verb::Act, &about, &request, read_acted)
            .await
            .map(|_| ())
    }

    /// What `pr` changes, its patch cut to `limit` bytes, or `None` when it
    /// has no `diff`.
    pub(crate) async fn diff(&self, pr: &PrId, limit: u64) -> Result<Option<Changes>, CallFailed> {
        let ready = self.source.ready().await?;
        if !self.offers(&ready).await?.diff {
            return Ok(None);
        }
        let answer = ready
            .ask(Verb::Diff, &pr.to_string(), &self.request(pr), read_diff)
            .await?;
        answer::diff(answer, limit)
            .map(Some)
            .map_err(|why| CallFailed::bad_answer(Verb::Diff, why))
    }

    /// Whether `reference` is one of its forge's links or ids, which only
    /// its `resolve` reads. While it doesn't answer `describe`, what it last
    /// said still holds.
    pub(crate) async fn claims(&self, reference: &str) -> Claim {
        let offers = match self.offers_or_recent_failure().await {
            Ok(offers) => offers,
            Err(failed) => match self.described().last.clone() {
                Some((_, offers)) => offers,
                None => return Claim::Unsaid(failed),
            },
        };
        if offers.links.claims(reference) {
            Claim::Yes
        } else {
            Claim::No
        }
    }

    /// Whether a checkout is looked up with its commit ([`Head::Commit`]),
    /// as what `describe` last said, however long ago; `None` when it has
    /// said nothing yet. It never runs the adapter.
    pub(crate) fn goes_by_commit(&self) -> Option<bool> {
        let described = self.described();
        let (_, offers) = described.last.as_ref()?;
        Some(offers.by_commit)
    }

    /// [`Self::goes_by_commit`] of the entry this one replaced. Until this
    /// one describes itself, a branch is looked up as it was, so what its
    /// lookup found stays on screen.
    pub(crate) fn went_by_commit(&self) -> Option<bool> {
        self.went_by_commit
    }

    /// [`Self::goes_by_commit`] for a read, which waits for `describe` when
    /// it has said nothing yet, or not for [`DESCRIBED_FOR`].
    pub(crate) async fn learn_goes_by_commit(&self) -> Result<bool, CallFailed> {
        let offers = self.offers(&self.source.ready().await?).await?;
        Ok(offers.by_commit)
    }

    /// [`Self::offers`], or why it failed when that is less than
    /// [`FAILED_FOR`] ago: an adapter that hangs doesn't hold up each
    /// reference anew.
    async fn offers_or_recent_failure(&self) -> Result<Arc<Offers>, CallFailed> {
        if let Some(script) = self.source.as_script() {
            return Ok(Arc::clone(&script.offers));
        }
        if let Some((at, failed)) = &self.described().failed {
            if at.elapsed() < FAILED_FOR {
                return Err(failed.clone());
            }
        }
        let asked = async { self.offers(&self.source.ready().await?).await }.await;
        if let Err(failed) = &asked {
            self.described().failed = Some((Instant::now(), failed.clone()));
        }
        asked
    }

    /// The pull request `reference`, which it claims, names as `resolve`
    /// reads it: `None` when it is none of the forge's. The reference is at
    /// most [`rho_protocol::forge_adapter::REFERENCE_MAX_CHARS`] characters.
    pub(crate) async fn resolve(&self, reference: &str) -> Result<Option<PrId>, CallFailed> {
        let ready = self.source.ready().await?;
        let host = self.source.host();
        let request = ResolveRequest::new(host, reference);
        let answer = ready
            .ask(Verb::Resolve, "", &request, read_resolved)
            .await?;
        answer
            .map(|answer| answer::resolved(host, answer))
            .transpose()
            .map_err(|why| CallFailed::bad_answer(Verb::Resolve, why))
    }

    /// What it said it can do, asked again once that is
    /// [`DESCRIBED_FOR`] old.
    async fn offers(&self, ready: &Ready<'_>) -> Result<Arc<Offers>, CallFailed> {
        let kept = self.described().last.clone();
        match kept {
            Some((at, offers))
                if at.elapsed() < DESCRIBED_FOR || self.source.as_script().is_some() =>
            {
                Ok(offers)
            }
            Some(_) | None => self.describe(ready).await,
        }
    }

    async fn describe(&self, ready: &Ready<'_>) -> Result<Arc<Offers>, CallFailed> {
        let request = HostRequest::new(self.source.host());
        let asked = ready.ask(Verb::Describe, "", &request, read_description);
        let offers = Offers::try_from(asked.await?)
            .map_err(|why| CallFailed::bad_answer(Verb::Describe, why))?;
        let offers = Arc::new(offers);
        *self.described() = Described {
            last: Some((Instant::now(), Arc::clone(&offers))),
            failed: None,
        };
        Ok(offers)
    }

    fn described(&self) -> MutexGuard<'_, Described> {
        self.described
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    async fn summary(
        &self,
        ready: &Ready<'_>,
        pr: &PrId,
        offers: &Offers,
    ) -> Result<PrSummary, CallFailed> {
        self.fresh(ready, pr, offers)
            .await
            .map(|(summary, _)| summary)
    }

    /// The summary of `pr`, and the answer it was read from.
    async fn fresh(
        &self,
        ready: &Ready<'_>,
        pr: &PrId,
        offers: &Offers,
    ) -> Result<(PrSummary, Summary), CallFailed> {
        let answer = ready
            .ask(
                Verb::Summary,
                &pr.to_string(),
                &self.request(pr),
                read_summary,
            )
            .await?;
        let summary = answer::summary(About::This(pr), answer.clone(), offers)
            .map_err(|why| CallFailed::bad_answer(Verb::Summary, why))?;
        Ok((summary, answer))
    }

    async fn detail(
        &self,
        ready: &Ready<'_>,
        pr: &PrId,
        offers: &Offers,
    ) -> Result<PrDetail, CallFailed> {
        if !offers.detail {
            let summary = self.summary(ready, pr, offers).await?;
            return Ok(answer::detail_of(summary, offers));
        }
        let answer = ready
            .ask(
                Verb::Detail,
                &pr.to_string(),
                &self.request(pr),
                read_detail,
            )
            .await?;
        answer::detail(pr, answer, offers).map_err(|why| CallFailed::bad_answer(Verb::Detail, why))
    }

    async fn branch(
        &self,
        ready: &Ready<'_>,
        branch: &BranchId,
        offers: &Offers,
    ) -> Result<Found, CallFailed> {
        let host = self.source.host();
        let BranchId {
            repo: in_repo,
            head,
        } = branch;
        let about = format!("{}/{} {head}", in_repo.owner, in_repo.name);
        let request = match head {
            Head::Branch(branch) => BranchRequest::new(host, repo(in_repo), branch),
            // Only when it was asked `describe` anew since this read was
            // planned. The next lookup asks by branch alone.
            Head::Commit { .. } if !offers.by_commit => return Ok(Found::None),
            Head::Commit { oid, branch } => {
                let oid = CommitId::try_from(oid.clone())
                    .map_err(|error| CallFailed::new(FailedAs::Failed, error.to_string()))?;
                match branch {
                    Some(branch) => BranchRequest::new(host, repo(in_repo), branch).at(oid),
                    None => BranchRequest::detached(host, repo(in_repo), oid),
                }
            }
        };
        let answer = ready
            .ask(Verb::Branch, &about, &request, read_branch)
            .await?;
        let Some(answer) = answer else {
            return Ok(Found::None);
        };
        answer::summary(About::AnyOn(host), answer, offers)
            .map(|summary| Found::Pr(Box::new(summary)))
            .map_err(|why| CallFailed::bad_answer(Verb::Branch, why))
    }

    fn request(&self, pr: &PrId) -> PullRequestRequest {
        PullRequestRequest::new(self.source.host(), repo(&pr.repo), pr.number)
    }

    async fn answer(&self, ready: &Ready<'_>, offers: &Offers, ask: Ask<'_>) -> Answered {
        match ask {
            Ask::Branch(branch) => {
                Answered::Branch(branch.clone(), self.branch(ready, branch, offers).await)
            }
            Ask::Summary(pr) => {
                Answered::Summary(pr.clone(), self.summary(ready, pr, offers).await)
            }
            Ask::Detail(pr) => {
                let detail = self.detail(ready, pr, offers).await;
                Answered::Detail(pr.clone(), detail.map(Box::new))
            }
        }
    }

    /// Asks everything in `plan`, [`CALLS_AT_ONCE`] at a time. Each failure
    /// is its own branch's or pull request's. After one that
    /// [`may_be_out_of_reach`] no call starts until one that is running says
    /// otherwise. When none does, it may be their repositories that are
    /// broken, so one call each asks about others. When those say the same,
    /// or there are none, the rest fail without a call: they would hold up
    /// the host's reads for up to a minute per [`CALLS_AT_ONCE`] of them.
    async fn read_plan(&self, plan: &FetchPlan) -> Result<Batch, CallFailed> {
        let ready = &self.source.ready().await?;
        let offers = &*self.offers(ready).await?;
        let branches = plan.branches.iter().map(Ask::Branch);
        let links = plan.links.iter().map(Ask::Summary);
        let details = plan.details.iter().map(Ask::Detail);
        let mut asks: VecDeque<_> = branches.chain(links).chain(details).collect();
        let call = |ask| async move {
            let repo = Ask::repo(ask);
            let started = Instant::now();
            let answered = self.answer(ready, offers, ask).await;
            (repo, answered, started.elapsed())
        };
        let mut batch = Batch::default();
        let mut running = FuturesUnordered::new();
        running.extend(asks.drain(..asks.len().min(CALLS_AT_ONCE)).map(call));
        // The repositories of the slow failures since a call last said that
        // the forge is there.
        let mut silent = HashSet::new();
        let mut asked_others = false;
        while let Some((repo, answered, took)) = running.next().await {
            if may_be_out_of_reach(answered.failed_as(), took) {
                silent.insert(repo);
                if running.is_empty() && !asked_others {
                    asked_others = true;
                    // The silent ones go last, or an answer about another
                    // would only start more calls about them.
                    asks.make_contiguous()
                        .sort_by_key(|ask| silent.contains(ask.repo()));
                    running.extend(take_one_per_repo(&mut asks, &mut silent).map(call));
                }
            } else {
                silent.clear();
                asked_others = false;
                let free = asks.len().min(CALLS_AT_ONCE - running.len());
                running.extend(asks.drain(..free).map(call));
            }
            answered.keep(&mut batch);
        }
        for ask in asks {
            ask.given_up().keep(&mut batch);
        }
        Ok(batch)
    }
}

/// Whether a call that `took` this long, and failed as `failed` if it did,
/// may have failed because the forge is out of reach, and not for its own
/// branch or pull request alone.
pub(super) fn may_be_out_of_reach(failed: Option<FailedAs>, took: Duration) -> bool {
    match failed {
        Some(FailedAs::TimedOut | FailedAs::Failed) => took >= SLOW_FAILURE,
        // The forge answered, or the program never ran.
        None
        | Some(
            FailedAs::NoProgram
            | FailedAs::NoVariable
            | FailedAs::NotStarted
            | FailedAs::BadAnswer
            | FailedAs::NotFound
            | FailedAs::SignedOut,
        ) => false,
    }
}

/// Takes the first of `asks` about each repository that isn't in `asked`
/// yet, up to [`CALLS_AT_ONCE`], and adds those repositories to it.
fn take_one_per_repo<'a>(
    asks: &mut VecDeque<Ask<'a>>,
    asked: &mut HashSet<&'a RepoId>,
) -> impl Iterator<Item = Ask<'a>> {
    let mut taken = Vec::new();
    asks.retain(|ask| {
        let take = taken.len() < CALLS_AT_ONCE && asked.insert(ask.repo());
        if take {
            taken.push(*ask);
        }
        !take
    });
    taken.into_iter()
}

/// Whether `summary` may merge at `head`, the commit the person saw, and
/// `seen`, what they saw of every head, or why not. A commit id is hex,
/// whose case says nothing.
fn may_merge(summary: &PrSummary, head: &str, seen: Option<&str>) -> Result<(), String> {
    match summary.state {
        PrState::Open | PrState::Draft => {}
        PrState::Merged => return Err("The pull request is merged already.".to_owned()),
        PrState::Closed => return Err("The pull request is closed.".to_owned()),
    }
    may_act_at(summary, head, seen, "merge")
}

/// Whether `summary`'s head is still `head`, the commit the person saw, and,
/// for one that changes several repositories, its heads there still `seen`,
/// or why not, telling them to look again and then `then`. A `seen` that
/// `summary` has nothing to compare with, as when it no longer lists the
/// repositories, is refused too: the person saw heads it can't vouch for.
pub(super) fn may_act_at(
    summary: &PrSummary,
    head: &str,
    seen: Option<&str>,
    then: &str,
) -> Result<(), String> {
    let now = &summary.change.head_oid;
    if !now.eq_ignore_ascii_case(head) {
        let short = now.get(..7).unwrap_or(now);
        return Err(format!(
            "The pull request has changed since you saw it: its head is now {short}. Look at it again, then {then}."
        ));
    }
    let repos = summary.change.repos.len();
    match (summary.change.seen(), seen) {
        (None, None) => Ok(()),
        (None, Some(_)) => Err(format!(
            "The pull request has changed since you saw it: it no longer lists the repositories it changes. Look at it again, then {then}."
        )),
        (Some(now), Some(seen)) if now.eq_ignore_ascii_case(seen) => Ok(()),
        (Some(_), Some(_)) => Err(format!(
            "The pull request has changed since you saw it: one of the {repos} repositories it changes has a new head. Look at it again, then {then}."
        )),
        (Some(_), None) => Err(format!(
            "The pull request changes {repos} repositories, and the request doesn't say which heads you saw there: send `seen` as its summary gives it."
        )),
    }
}

fn repo(repo: &RepoId) -> Repo {
    Repo::new(&repo.owner, &repo.name)
}

impl<'a> Ask<'a> {
    fn repo(self) -> &'a RepoId {
        match self {
            Self::Branch(branch) => &branch.repo,
            Self::Summary(pr) | Self::Detail(pr) => &pr.repo,
        }
    }

    fn given_up(self) -> Answered {
        let failed = || {
            let why = "The adapter's last calls all failed slowly, so rho didn't make this one.";
            CallFailed::new(FailedAs::TimedOut, why)
        };
        match self {
            Self::Branch(branch) => Answered::Branch(branch.clone(), Err(failed())),
            Self::Summary(pr) => Answered::Summary(pr.clone(), Err(failed())),
            Self::Detail(pr) => Answered::Detail(pr.clone(), Err(failed())),
        }
    }
}

impl Answered {
    fn failed_as(&self) -> Option<FailedAs> {
        let failed = match self {
            Self::Branch(_, found) => found.as_ref().err(),
            Self::Summary(_, summary) => summary.as_ref().err(),
            Self::Detail(_, detail) => detail.as_ref().err(),
        };
        failed.map(|failed| failed.kind)
    }

    fn keep(self, batch: &mut Batch) {
        match self {
            Self::Branch(branch, Ok(found)) => batch.branches.push((branch, found)),
            Self::Branch(branch, Err(failed)) => batch
                .failed_branches
                .push((branch, ReadError::Script(failed))),
            Self::Summary(pr, Ok(summary)) => {
                batch.links.push((pr, Found::Pr(Box::new(summary))));
            }
            Self::Detail(pr, Ok(detail)) => batch.details.push((pr, Some(*detail))),
            Self::Summary(pr, Err(failed)) | Self::Detail(pr, Err(failed)) => {
                batch.failed_prs.push((pr, ReadError::Script(failed)));
            }
        }
    }
}

impl Forge for ScriptForge {
    fn reference(
        &self,
        text: &str,
        origin: Option<&RepoId>,
    ) -> Result<super::super::target::Named, &'static str> {
        let mut named = super::super::target::adapter_reference(text, origin)?;
        if let Some(page) = self
            .source
            .as_script()
            .and_then(|script| script.page(&named.pr))
        {
            named.url = page;
        }
        Ok(named)
    }

    fn repository(&self, url: &str) -> Option<RepoId> {
        RepoId::from_url_nested(url)
    }

    fn script(self: Arc<Self>) -> Option<Arc<Self>> {
        Some(self)
    }

    fn split(&self, plan: FetchPlan) -> Vec<FetchPlan> {
        gh_query::split(plan)
    }

    fn read<'a>(
        &'a self,
        _host: &'a str,
        plan: &'a FetchPlan,
    ) -> Pin<Box<dyn Future<Output = Result<Batch, ReadError>> + Send + 'a>> {
        Box::pin(async move { self.read_plan(plan).await.map_err(ReadError::Script) })
    }

    /// Never asked: only a host without an entry is served by who holds a
    /// sign-in for it.
    fn signed_in<'a>(
        &'a self,
        _host: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, ReadError>> + Send + 'a>> {
        Box::pin(std::future::ready(Ok(false)))
    }
}
