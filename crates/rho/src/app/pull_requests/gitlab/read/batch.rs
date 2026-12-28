//! A project unlocks branch searches; each result can start its MR immediately.
//! A slow search must not hold up unrelated summaries or details.
use std::collections::{HashMap, HashSet};

use futures_util::{future::BoxFuture, stream::FuturesUnordered, FutureExt, StreamExt};
use tokio::time::{timeout_at, Instant};

use super::super::super::{
    adapter::SLOW_FAILURE,
    checkout::RESOLVES_AT_ONCE,
    model::{Batch, BranchId, FetchPlan, RepoId, Viewer},
};
use super::super::{encode, project, timed_out, User, DEADLINE};
use super::{
    pick, Candidate, Found, GitLab, MergeRequest, PrDetail, PrId, Project, ReadError, PAGE,
};

// Reuse the sidebar's measured subprocess fan-out (also the adapter read
// limit). Count independent lookups, not the parallel parts of one detail.
struct Budget {
    slots: tokio::sync::Semaphore,
    end: Instant,
}

impl Budget {
    async fn run<T>(
        &self,
        lookup: impl std::future::Future<Output = Result<T, ReadError>>,
    ) -> Result<T, ReadError> {
        timeout_at(self.end, async {
            let _slot = self
                .slots
                .acquire()
                .await
                .expect("batch never closes its semaphore");
            // timeout_at polls its future first, even for queued work at expiry.
            if Instant::now() >= self.end {
                return Err(timed_out());
            }
            lookup.await
        })
        .await
        .unwrap_or_else(|_| Err(timed_out()))
    }
}

enum Answer<'a> {
    Project(
        &'a RepoId,
        Vec<&'a BranchId>,
        String,
        Result<Option<Project>, ReadError>,
    ),
    Branch(&'a BranchId, Result<Result<u32, Found>, ReadError>),
    Mr(PrId, Result<Option<Box<MergeRequest>>, ReadError>),
    Detail(PrId, Result<Box<PrDetail>, ReadError>),
}

impl Answer<'_> {
    /// Whether GitLab said anything, that something isn't there included.
    fn heard(&self) -> bool {
        match self {
            Self::Project(_, _, _, result) => result.is_ok(),
            Self::Branch(_, result) => result.is_ok(),
            Self::Mr(_, result) => result.is_ok(),
            Self::Detail(_, result) => result.is_ok(),
        }
    }
}

pub(in super::super) async fn read(api: &GitLab, plan: &FetchPlan) -> Result<Batch, ReadError> {
    let started = Instant::now();
    let budget = &Budget {
        slots: tokio::sync::Semaphore::new(RESOLVES_AT_ONCE),
        end: started + DEADLINE,
    };
    let viewer = budget.run(api.get::<User>("user")).shared();
    let mut batch = Batch::default();
    let mut running: FuturesUnordered<BoxFuture<'_, Answer<'_>>> = FuturesUnordered::new();
    let mut projects: HashMap<_, Vec<_>> = HashMap::new();
    for branch in &plan.branches {
        projects.entry(&branch.repo).or_default().push(branch);
    }
    for (repo, branches) in projects {
        match project(repo) {
            Ok(path) => running.push(
                async move {
                    let result = budget.run(api.get(&path)).await;
                    Answer::Project(repo, branches, path, result)
                }
                .boxed(),
            ),
            Err(error) => batch.missing.push((repo.clone(), error.to_string())),
        }
    }
    let mut requested = HashSet::new();
    let mut request = |pr: &PrId| {
        requested.insert(pr.clone()).then(|| {
            let pr = pr.clone();
            async move {
                let result = budget
                    .run(async {
                        let path = format!("{}/merge_requests/{}", project(&pr.repo)?, pr.number);
                        api.get(&path).await
                    })
                    .await;
                Answer::Mr(pr, result)
            }
            .boxed()
        })
    };
    running.extend(
        plan.links
            .iter()
            .chain(&plan.details)
            .filter_map(&mut request),
    );
    // A branch may discover its MR before or after the direct lookup finishes.
    let mut matches = Vec::new();
    let mut summaries = HashMap::new();
    let mut heard = false;
    while let Some(answer) = running.next().await {
        heard |= answer.heard();
        match answer {
            Answer::Project(repo, branches, path, result) => {
                let info = match result {
                    Ok(Some(info)) => info,
                    Ok(None) => {
                        batch.missing.push((
                            repo.clone(),
                            "GitLab project not found or inaccessible.".into(),
                        ));
                        continue;
                    }
                    Err(error @ (ReadError::SignedOut(_) | ReadError::NotInstalled(_))) => {
                        return Err(error)
                    }
                    Err(error) => {
                        batch.failed_branches.extend(
                            branches
                                .into_iter()
                                .map(|branch| (branch.clone(), error.clone())),
                        );
                        continue;
                    }
                };
                for branch in branches {
                    let Some(name) = branch
                        .head
                        .branch()
                        .filter(|name| Some(*name) != info.default_branch.as_deref())
                    else {
                        batch.branches.push((branch.clone(), Found::None));
                        continue;
                    };
                    let query = format!("{path}/merge_requests?scope=all&state=all&source_branch={}&order_by=created_at&sort=desc&per_page={PAGE}", encode(name));
                    running.push(
                        async move {
                            let result = budget
                                .run(api.get::<Vec<Candidate>>(&query))
                                .await
                                .and_then(|rows| {
                                    rows.ok_or_else(|| {
                                        ReadError::Failed(
                                            "GitLab could not list merge requests.".into(),
                                        )
                                    })
                                })
                                .map(|rows| pick(rows, info.id));
                            Answer::Branch(branch, result)
                        }
                        .boxed(),
                    );
                }
                batch
                    .default_branches
                    .push((repo.clone(), info.default_branch));
            }
            Answer::Branch(branch, Ok(Ok(number))) => {
                let pr = PrId {
                    repo: branch.repo.clone(),
                    number,
                };
                if let Some(lookup) = request(&pr) {
                    running.push(lookup);
                }
                matches.push((branch, pr));
            }
            Answer::Branch(branch, Ok(Err(found))) => batch.branches.push((branch.clone(), found)),
            Answer::Branch(branch, Err(error)) => {
                batch.failed_branches.push((branch.clone(), error))
            }
            Answer::Mr(pr, Err(error)) => {
                if matches!(error, ReadError::SignedOut(_) | ReadError::NotInstalled(_)) {
                    return Err(error);
                }
                if plan.links.contains(&pr) || plan.details.contains(&pr) {
                    batch.failed_prs.push((pr.clone(), error.clone()));
                }
                summaries.insert(pr, Err(error));
            }
            Answer::Mr(pr, Ok(mr)) => {
                let found = mr
                    .as_ref()
                    .map_or(Found::None, |mr| Found::Pr(Box::new(mr.summary(&pr))));
                summaries.insert(pr.clone(), Ok(found.clone()));
                if plan.links.contains(&pr) {
                    batch.links.push((pr.clone(), found.clone()));
                }
                if !plan.details.contains(&pr) {
                    continue;
                }
                let (Some(mr), Found::Pr(summary)) = (mr, found) else {
                    batch.details.push((pr, None));
                    continue;
                };
                let viewer = viewer.clone();
                running.push(
                    async move {
                        let result = async {
                            let path =
                                format!("{}/merge_requests/{}", project(&pr.repo)?, pr.number);
                            let (detail, account) =
                                tokio::join!(budget.run(mr.detail(api, &path, *summary)), viewer,);
                            let mut detail = detail?;
                            if let Ok(Some(user)) = account {
                                if !user.username.is_empty() {
                                    detail.viewer = Viewer::Login(user.username);
                                }
                            }
                            Ok(detail)
                        }
                        .await;
                        Answer::Detail(pr, result.map(Box::new))
                    }
                    .boxed(),
                );
            }
            Answer::Detail(pr, Ok(detail)) => batch.details.push((pr, Some(*detail))),
            Answer::Detail(pr, Err(error)) => batch.failed_prs.push((pr, error)),
        }
    }
    for (branch, pr) in matches {
        match &summaries[&pr] {
            Ok(found) => batch.branches.push((branch.clone(), found.clone())),
            Err(error) => batch.failed_branches.push((branch.clone(), error.clone())),
        }
    }
    if !heard && started.elapsed() >= SLOW_FAILURE {
        let prs = batch.failed_prs.iter().map(|(_, error)| error);
        let branches = batch.failed_branches.iter().map(|(_, error)| error);
        batch.out_of_reach = prs.chain(branches).next().cloned();
    }
    Ok(batch)
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests;
