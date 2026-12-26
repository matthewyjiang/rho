//! [`ScriptedForge`], the [`Forge`] the PR service's tests read from.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::{self, Future},
    pin::Pin,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use tokio::sync::{mpsc, watch, Notify, Semaphore};

use super::{
    forge::Forge,
    gh::{ReadError, GH_ACTIONS},
    gh_query,
    model::{
        Batch, BranchId, Budget, ChangeKey, CheckRun, CheckStatus, CustomOffers, FetchPlan, Found,
        Head, MergeMethod, Mergeable, PrDetail, PrId, PrState, PrSummary, RepoId, Review, Rollup,
    },
    registry::ForgeRegistry,
};

/// The default branch of every repository a [`ScriptedForge`] answers for.
pub(crate) const DEFAULT_BRANCH: &str = "main";

/// A forge that answers every read from the pull requests a test put in it
/// ([`Self::set`]) and the branches it gave them ([`Self::set_branch`]),
/// the way GitHub would answer that plan, and records each plan it was
/// asked. Every repository's default branch is [`DEFAULT_BRANCH`]. A
/// failure queued with [`Self::fail_next`] answers the next read instead,
/// and one that [`Self::hang`]s answers none until it [`Self::resume`]s. It holds a sign-in for every
/// host unless [`Self::sign_out`] says otherwise.
#[derive(Default)]
pub(crate) struct ScriptedForge {
    world: Mutex<World>,
    asked: Mutex<Vec<FetchPlan>>,
    hangs: watch::Sender<bool>,
    waited_on: Notify,
    /// See [`Self::step`].
    steps: OnceLock<Steps>,
}

struct Steps {
    started: mpsc::UnboundedSender<Vec<String>>,
    go: Semaphore,
}

#[derive(Default)]
struct World {
    prs: HashMap<PrId, PrDetail>,
    /// The PR each branch has.
    branches: HashMap<BranchId, PrId>,
    failures: VecDeque<ReadError>,
    budget: Option<Budget>,
    signed_out: bool,
    /// See [`ScriptedForge::silence`].
    silent: HashSet<u32>,
}

impl ScriptedForge {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The PR now reads as `detail`, its summary included.
    pub(crate) fn set(&self, detail: PrDetail) {
        self.world().prs.insert(detail.summary.id.clone(), detail);
    }

    /// Pull request `target` (`owner/name#N`) now reads open on one head,
    /// merging cleanly, with checks `running` still running and `failed`
    /// failed. For tests outside this module, which cannot name a
    /// [`PrDetail`]. Its change key moves with each failure, as GitHub's
    /// does.
    pub(crate) fn set_open(&self, target: &str, running: &[&str], failed: &[&str]) {
        let id = PrId::parse(target, None).expect("an owner/name#N target");
        let check = |name: &str, status: CheckStatus| CheckRun {
            name: name.to_owned(),
            workflow: None,
            status,
            url: Some(format!("https://ci.example/{name}")),
            required: None,
        };
        let checks: Vec<CheckRun> = failed
            .iter()
            .map(|name| check(name, CheckStatus::Failed))
            .chain(running.iter().map(|name| check(name, CheckStatus::Running)))
            .collect();
        let rollup = match (failed.is_empty(), running.is_empty()) {
            (false, _) => Rollup::Failing,
            (true, false) => Rollup::Pending,
            (true, true) => Rollup::None,
        };
        let url = id.url();
        self.set(PrDetail {
            summary: PrSummary {
                id,
                title: "Widgets".into(),
                url,
                state: PrState::Open,
                change: ChangeKey {
                    updated_at: format!("2026-11-22T00:{:02}:00Z", failed.len()),
                    head_oid: "1a2b3c4d5e6f".into(),
                    repos: Vec::new(),
                    rollup,
                },
                opened_at: None,
                merged_at: None,
                mergeable: Some(Mergeable::Yes),
                review: Some(Review::None),
            },
            author: "me".into(),
            head: "feature".into(),
            base: "main".into(),
            body: String::new(),
            additions: Some(1),
            deletions: Some(1),
            changed_files: Some(1),
            checks_total: u32::try_from(checks.len()).expect("a few checks"),
            queued_workflows: 0,
            unread_suites: 0,
            checks,
            posts: Vec::new(),
            older_posts: 0,
            threads: Vec::new(),
            older_threads: 0,
            merge_methods: vec![MergeMethod::Squash],
            viewer: super::model::Viewer::Login("me".into()),
            merged_by: None,
            merge_commit: None,
            actions: GH_ACTIONS.to_vec(),
            custom: CustomOffers::default(),
        });
    }

    /// Pull request `target` (`owner/name#N`), which [`Self::set_open`] put
    /// here, now reads merged into its base.
    pub(crate) fn set_merged(&self, target: &str) {
        let id = PrId::parse(target, None).expect("an owner/name#N target");
        let mut world = self.world();
        let detail = world
            .prs
            .get_mut(&id)
            .expect("the pull request was set open");
        detail.summary.state = PrState::Merged;
        detail.summary.change.updated_at = "2026-11-22T01:00:00Z".into();
        detail.summary.mergeable = Some(Mergeable::Unknown);
    }

    /// Branch `branch` of pull request `target`'s (`owner/name#N`)
    /// repository now has that PR, which reads as [`Self::set`] or
    /// [`Self::set_open`] put it.
    pub(crate) fn set_branch(&self, target: &str, branch: &str) {
        let id = PrId::parse(target, None).expect("an owner/name#N target");
        let branch = BranchId {
            repo: id.repo.clone(),
            head: Head::Branch(branch.to_owned()),
        };
        self.world().branches.insert(branch, id);
    }

    /// A lookup of `lookup` now finds pull request `target`
    /// (`owner/name#N`), which reads as [`Self::set`] or [`Self::set_open`]
    /// put it.
    pub(crate) fn set_lookup(&self, target: &str, lookup: BranchId) {
        let id = PrId::parse(target, None).expect("an owner/name#N target");
        self.world().branches.insert(lookup, id);
    }

    /// The next read fails with `error`.
    pub(crate) fn fail_next(&self, error: ReadError) {
        self.world().failures.push_back(error);
    }

    /// The next read fails as one past its deadline does. For tests outside
    /// this module, which cannot name a [`ReadError`].
    pub(crate) fn time_out_next(&self) {
        self.fail_next(ReadError::Failed("timed out".into()));
    }

    /// No read is answered from now on, as from a host that is down.
    pub(crate) fn hang(&self) {
        self.hangs.send_replace(true);
    }

    /// Resolves once a read hangs.
    pub(crate) async fn waited_on(&self) {
        self.waited_on.notified().await;
    }

    /// Every read is answered again. Resolves once those that hang got their
    /// answer, or were dropped.
    pub(crate) async fn resume(&self) {
        self.hangs.send_replace(false);
        self.hangs.closed().await;
    }

    /// From now on each read says here what it asks as it starts, each branch
    /// by name and each pull request as `#N`, then waits for [`Self::go`].
    pub(crate) fn step(&self) -> mpsc::UnboundedReceiver<Vec<String>> {
        let (started, reads) = mpsc::unbounded_channel();
        let go = Semaphore::new(0);
        assert!(self.steps.set(Steps { started, go }).is_ok());
        reads
    }

    /// Lets `reads` more reads answer.
    pub(crate) fn go(&self, reads: usize) {
        self.steps.get().expect("it steps").go.add_permits(reads);
    }

    /// A read of a pull request with one of these `numbers` says that the
    /// forge is out of reach.
    pub(crate) fn silence(&self, numbers: &[u32]) {
        self.world().silent = numbers.iter().copied().collect();
    }

    /// It holds no sign-in from now on.
    pub(crate) fn sign_out(&self) {
        self.world().signed_out = true;
    }

    /// Every answer from now on tells this budget.
    pub(crate) fn budget(&self, budget: Budget) {
        self.world().budget = Some(budget);
    }

    /// The plans asked since the last call, oldest first.
    pub(crate) fn take_asked(&self) -> Vec<FetchPlan> {
        std::mem::take(&mut *self.asked.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.world.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn answer(&self, plan: &FetchPlan) -> Result<Batch, ReadError> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(plan.clone());
        let mut world = self.world();
        if let Some(error) = world.failures.pop_front() {
            return Err(error);
        }
        let summary = |pr: &PrId| {
            world.prs.get(pr).map_or(Found::None, |detail| {
                Found::Pr(Box::new(detail.summary.clone()))
            })
        };
        let branches = plan
            .branches
            .iter()
            .map(|branch| {
                let found = world.branches.get(branch).map_or(Found::None, summary);
                (branch.clone(), found)
            })
            .collect();
        let mut repos: Vec<&RepoId> = Vec::new();
        let named = plan
            .branches
            .iter()
            .map(|branch| &branch.repo)
            .chain(plan.links.iter().chain(&plan.details).map(|pr| &pr.repo));
        for repo in named {
            if !repos.contains(&repo) {
                repos.push(repo);
            }
        }
        let default_branches = repos
            .into_iter()
            .map(|repo| (repo.clone(), Some(DEFAULT_BRANCH.to_owned())))
            .collect();
        let links = plan
            .links
            .iter()
            .map(|pr| (pr.clone(), summary(pr)))
            .collect();
        let details = plan
            .details
            .iter()
            .map(|pr| (pr.clone(), world.prs.get(pr).cloned()))
            .collect();
        let mut prs = plan.links.iter().chain(&plan.details);
        let silent = prs.any(|pr| world.silent.contains(&pr.number));
        Ok(Batch {
            budget: world.budget.clone(),
            default_branches,
            branches,
            links,
            details,
            missing: Vec::new(),
            failed_branches: Vec::new(),
            failed_prs: Vec::new(),
            out_of_reach: silent.then(|| ReadError::Failed("out of reach".into())),
        })
    }
}

/// The scripted forge as the built-in `gh`, for tests that need no other.
impl From<Arc<ScriptedForge>> for ForgeRegistry {
    fn from(gh: Arc<ScriptedForge>) -> Self {
        Self::built_in(gh)
    }
}

impl Forge for ScriptedForge {
    fn split(&self, plan: FetchPlan) -> Vec<FetchPlan> {
        gh_query::split(plan)
    }

    /// One thing each, pull requests by number, while it steps.
    fn batches(&self, plan: FetchPlan) -> Vec<FetchPlan> {
        if self.steps.get().is_none() {
            return self.split(plan);
        }
        let mut batches = plan.chunks(1);
        batches.sort_by_key(|plan| {
            let mut prs = plan.links.iter().chain(&plan.details);
            prs.next().map(|pr| pr.number)
        });
        batches
    }

    fn read<'a>(
        &'a self,
        _host: &'a str,
        plan: &'a FetchPlan,
    ) -> Pin<Box<dyn Future<Output = Result<Batch, ReadError>> + Send + 'a>> {
        if let Some(Steps { started, go }) = self.steps.get() {
            let branches = plan.branches.iter().map(|branch| branch.head.to_string());
            let prs = plan.links.iter().chain(&plan.details);
            let asked = branches.chain(prs.map(|pr| format!("#{}", pr.number)));
            // A test may have seen all it wants to.
            let _ = started.send(asked.collect());
            return Box::pin(async move {
                go.acquire().await.expect("never closed").forget();
                self.answer(plan)
            });
        }
        let mut hangs = self.hangs.subscribe();
        if *hangs.borrow() {
            self.waited_on.notify_one();
            return Box::pin(async move {
                let resumed = hangs.wait_for(|hangs| !hangs).await;
                drop(resumed.expect("the forge outlives its reads"));
                self.answer(plan)
            });
        }
        Box::pin(future::ready(self.answer(plan)))
    }

    fn signed_in<'a>(
        &'a self,
        _host: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, ReadError>> + Send + 'a>> {
        Box::pin(future::ready(Ok(!self.world().signed_out)))
    }
}
