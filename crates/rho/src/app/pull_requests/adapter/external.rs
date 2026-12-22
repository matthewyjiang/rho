//! [`ExternalForge`]: reads, acts and says how it is through an adapter.

use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, PoisonError,
    },
    time::{Duration, Instant},
};

use futures_util::{stream, StreamExt as _};
use rho_protocol::{
    forge_adapter::{
        read_acted, read_branch, read_description, read_detail, read_status, read_summary,
        ActRequest, Action, BranchRequest, CommitId, HostRequest, MergeMethod, PullRequestRequest,
        Repo, Status,
    },
    methods::{ForgePullRequestAction, PullRequestActionKind, PullRequestMergeMethod},
};

use super::{
    answer::{self, About, Offers},
    run::{Adapter, AdapterFailed, FailedAs, Ready, Verb},
};
use crate::{
    app::{
        pull_requests::{
            gh::{Forge, ReadError},
            model::{
                Batch, BranchId, FetchPlan, Found, PrDetail, PrId, PrState, PrSummary, RepoId,
            },
        },
        user_login::UserLogin,
    },
    config::{AdapterConfig, ForgeProgram},
};

/// How many calls of one adapter a read runs at once.
///
/// Receipt (2026-12-21, a Python adapter on a local Gitea 28.5.0, 24 cores):
/// 100 summaries took 19.3 s one at a time, 4.5 s at 4, 2.3 s at 8 and 2.3 s
/// at 16, where the slowest call went from 0.4 s to 1.0 s; 25 details took
/// 4.1 s, 1.1 s, 1.0 s and 1.1 s.
pub(super) const CALLS_AT_ONCE: usize = 8;

/// How long rho believes what an adapter's `describe` said. Listing the
/// forges asks it anew, and so does any edit of `[forges]`.
const DESCRIBED_FOR: Duration = Duration::from_secs(10 * 60);

/// The forge of a host whose entry has a `command`: it runs that adapter
/// once for each branch, summary and detail a read asks.
pub(crate) struct ExternalForge {
    adapter: Adapter,
    /// What `describe` last answered, and when.
    described: Mutex<Option<(Instant, Arc<Offers>)>>,
}

/// How an adapter is, for `rho/forge/list`.
pub(crate) struct Look {
    /// Where its program is, once found.
    pub(crate) program: Option<PathBuf>,
    pub(crate) offers: Option<Arc<Offers>>,
    /// What `status` said; `None` from an adapter without one.
    pub(crate) status: Result<Option<Status>, AdapterFailed>,
}

/// One call a read makes.
enum Ask<'a> {
    Branch(&'a BranchId),
    Summary(&'a PrId),
    Detail(&'a PrId),
}

/// What one [`Ask`] found.
enum Answered {
    Branch(BranchId, Result<Found, AdapterFailed>),
    Summary(PrId, Result<PrSummary, AdapterFailed>),
    Detail(PrId, Result<PrDetail, AdapterFailed>),
}

impl ExternalForge {
    /// The adapter `config` names, for `host`, run with what `login` gives.
    pub(crate) fn new(host: String, config: AdapterConfig, login: Arc<UserLogin>) -> Self {
        Self {
            adapter: Adapter::new(host, config, login),
            described: Mutex::default(),
        }
    }

    /// The program as the entry names it.
    pub(crate) fn named(&self) -> &ForgeProgram {
        self.adapter.named()
    }

    /// How it is now: asks `describe`, whatever it said before, and
    /// `status` when it has one.
    pub(crate) async fn look(&self) -> Look {
        let ready = match self.adapter.ready().await {
            Ok(ready) => ready,
            Err(failed) => {
                return Look {
                    program: None,
                    offers: None,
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
            let request = HostRequest::new(self.adapter.host());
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

    /// Does `action` to `pr`. A merge reads the summary again first, and is
    /// refused when the head is no longer the commit the person saw; the
    /// adapter then passes that commit to its forge, which refuses a push
    /// that came since.
    pub(crate) async fn act(
        &self,
        pr: &PrId,
        action: ForgePullRequestAction,
    ) -> Result<(), AdapterFailed> {
        let refused = |why: String| Err(AdapterFailed::new(FailedAs::Failed, why));
        let ready = self.adapter.ready().await?;
        let offers = self.offers(&ready).await?;
        let (kind, action) = match action {
            ForgePullRequestAction::Comment { body } => {
                (PullRequestActionKind::Comment, Action::comment(body))
            }
            ForgePullRequestAction::Ready => (PullRequestActionKind::Ready, Action::Ready),
            ForgePullRequestAction::Draft => (PullRequestActionKind::Draft, Action::Draft),
            ForgePullRequestAction::Merge { method, head_oid } => {
                let method = match method {
                    PullRequestMergeMethod::Merge => MergeMethod::Merge,
                    PullRequestMergeMethod::Squash => MergeMethod::Squash,
                    PullRequestMergeMethod::Rebase => MergeMethod::Rebase,
                    _ => return refused("rho doesn't know that merge method.".to_owned()),
                };
                let head_oid = CommitId::try_from(head_oid)
                    .map_err(|error| AdapterFailed::new(FailedAs::Failed, error.to_string()))?;
                (
                    PullRequestActionKind::Merge,
                    Action::merge(method, head_oid),
                )
            }
            _ => return refused("rho doesn't know that action.".to_owned()),
        };
        if !offers.actions.contains(&kind) {
            return refused(format!(
                "The forge adapter for {} doesn't do that to pull requests.",
                self.adapter.host()
            ));
        }
        if let Action::Merge { head_oid, .. } = &action {
            let summary = self.summary(&ready, pr, &offers).await?;
            may_merge(&summary, head_oid.as_str()).or_else(refused)?;
        }
        let request = ActRequest::new(self.adapter.host(), repo(&pr.repo), pr.number, action);
        let about = pr.to_string();
        ready
            .ask(Verb::Act, &about, &request, read_acted)
            .await
            .map(|_| ())
    }

    /// What it said it can do, asked again once that is
    /// [`DESCRIBED_FOR`] old.
    async fn offers(&self, ready: &Ready<'_>) -> Result<Arc<Offers>, AdapterFailed> {
        let kept = self
            .described
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match kept {
            Some((at, offers)) if at.elapsed() < DESCRIBED_FOR => Ok(offers),
            Some(_) | None => self.describe(ready).await,
        }
    }

    async fn describe(&self, ready: &Ready<'_>) -> Result<Arc<Offers>, AdapterFailed> {
        let request = HostRequest::new(self.adapter.host());
        let asked = ready.ask(Verb::Describe, "", &request, read_description);
        let offers = Arc::new(Offers::from(asked.await?));
        let mut described = self
            .described
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *described = Some((Instant::now(), Arc::clone(&offers)));
        Ok(offers)
    }

    async fn summary(
        &self,
        ready: &Ready<'_>,
        pr: &PrId,
        offers: &Offers,
    ) -> Result<PrSummary, AdapterFailed> {
        let answer = ready
            .ask(
                Verb::Summary,
                &pr.to_string(),
                &self.request(pr),
                read_summary,
            )
            .await?;
        answer::summary(About::This(pr), answer, offers)
            .map_err(|why| AdapterFailed::bad_answer(Verb::Summary, why))
    }

    async fn detail(
        &self,
        ready: &Ready<'_>,
        pr: &PrId,
        offers: &Offers,
    ) -> Result<PrDetail, AdapterFailed> {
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
        answer::detail(pr, answer, offers)
            .map_err(|why| AdapterFailed::bad_answer(Verb::Detail, why))
    }

    async fn branch(
        &self,
        ready: &Ready<'_>,
        branch: &BranchId,
        offers: &Offers,
    ) -> Result<Found, AdapterFailed> {
        let host = self.adapter.host();
        let BranchId {
            repo: in_repo,
            branch,
        } = branch;
        let request = BranchRequest::new(host, repo(in_repo), branch);
        let about = format!("{}/{} {branch}", in_repo.owner, in_repo.name);
        let answer = ready
            .ask(Verb::Branch, &about, &request, read_branch)
            .await?;
        let Some(answer) = answer else {
            return Ok(Found::None);
        };
        answer::summary(About::AnyOn(host), answer, offers)
            .map(|summary| Found::Pr(Box::new(summary)))
            .map_err(|why| AdapterFailed::bad_answer(Verb::Branch, why))
    }

    fn request(&self, pr: &PrId) -> PullRequestRequest {
        PullRequestRequest::new(self.adapter.host(), repo(&pr.repo), pr.number)
    }

    async fn answer(&self, ready: &Ready<'_>, offers: &Offers, ask: Ask<'_>) -> Answered {
        match ask {
            Ask::Branch(branch) => {
                Answered::Branch(branch.clone(), self.branch(ready, branch, offers).await)
            }
            Ask::Summary(pr) => {
                Answered::Summary(pr.clone(), self.summary(ready, pr, offers).await)
            }
            Ask::Detail(pr) => Answered::Detail(pr.clone(), self.detail(ready, pr, offers).await),
        }
    }

    /// Asks everything in `plan`, [`CALLS_AT_ONCE`] at a time. Each failure
    /// is its own branch's or pull request's. Once a call has hung while
    /// none has come back, the forge is taken to be down, and the rest fail
    /// without a call: they would hold up the host's reads for a minute per
    /// [`CALLS_AT_ONCE`] of them.
    async fn read_plan(&self, plan: &FetchPlan) -> Result<Batch, AdapterFailed> {
        let ready = &self.adapter.ready().await?;
        let offers = &*self.offers(ready).await?;
        let (hung, came_back) = (&AtomicBool::new(false), &AtomicBool::new(false));
        let branches = plan.branches.iter().map(Ask::Branch);
        let links = plan.links.iter().map(Ask::Summary);
        let details = plan.details.iter().map(Ask::Detail);
        let calls: Vec<_> = branches
            .chain(links)
            .chain(details)
            .map(|ask| async move {
                if hung.load(Ordering::Relaxed) && !came_back.load(Ordering::Relaxed) {
                    return ask.given_up();
                }
                let answered = self.answer(ready, offers, ask).await;
                let outcome = if answered.timed_out() {
                    hung
                } else {
                    came_back
                };
                outcome.store(true, Ordering::Relaxed);
                answered
            })
            .collect();
        let mut batch = Batch::default();
        let mut answers = stream::iter(calls).buffer_unordered(CALLS_AT_ONCE);
        while let Some(answered) = answers.next().await {
            answered.keep(&mut batch);
        }
        Ok(batch)
    }
}

/// Whether `summary` may merge at `head`, the commit the person saw, or why
/// not. A commit id is hex, whose case says nothing.
fn may_merge(summary: &PrSummary, head: &str) -> Result<(), String> {
    match summary.state {
        PrState::Open | PrState::Draft => {}
        PrState::Merged => return Err("The pull request is merged already.".to_owned()),
        PrState::Closed => return Err("The pull request is closed.".to_owned()),
    }
    let now = &summary.change.head_oid;
    if now.eq_ignore_ascii_case(head) {
        return Ok(());
    }
    let short = now.get(..7).unwrap_or(now);
    Err(format!(
        "The pull request has changed since you saw it: its head is now {short}. Look at it again, then merge."
    ))
}

fn repo(repo: &RepoId) -> Repo {
    Repo::new(&repo.owner, &repo.name)
}

impl Ask<'_> {
    fn given_up(self) -> Answered {
        let failed = || {
            let why = "The adapter answered none of rho's other calls in time, so rho didn't make this one.";
            AdapterFailed::new(FailedAs::TimedOut, why)
        };
        match self {
            Self::Branch(branch) => Answered::Branch(branch.clone(), Err(failed())),
            Self::Summary(pr) => Answered::Summary(pr.clone(), Err(failed())),
            Self::Detail(pr) => Answered::Detail(pr.clone(), Err(failed())),
        }
    }
}

impl Answered {
    fn timed_out(&self) -> bool {
        let failed = match self {
            Self::Branch(_, found) => found.as_ref().err(),
            Self::Summary(_, summary) => summary.as_ref().err(),
            Self::Detail(_, detail) => detail.as_ref().err(),
        };
        failed.is_some_and(|failed| failed.kind == FailedAs::TimedOut)
    }

    fn keep(self, batch: &mut Batch) {
        match self {
            Self::Branch(branch, Ok(found)) => batch.branches.push((branch, found)),
            Self::Branch(branch, Err(failed)) => batch
                .failed_branches
                .push((branch, ReadError::Adapter(failed))),
            Self::Summary(pr, Ok(summary)) => {
                batch.links.push((pr, Found::Pr(Box::new(summary))));
            }
            Self::Detail(pr, Ok(detail)) => batch.details.push((pr, Some(detail))),
            Self::Summary(pr, Err(failed)) | Self::Detail(pr, Err(failed)) => {
                batch.failed_prs.push((pr, ReadError::Adapter(failed)));
            }
        }
    }
}

impl Forge for ExternalForge {
    fn read<'a>(
        &'a self,
        _host: &'a str,
        plan: &'a FetchPlan,
    ) -> Pin<Box<dyn Future<Output = Result<Batch, ReadError>> + Send + 'a>> {
        Box::pin(async move { self.read_plan(plan).await.map_err(ReadError::Adapter) })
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
