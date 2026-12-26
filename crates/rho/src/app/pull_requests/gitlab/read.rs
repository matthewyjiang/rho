//! GitLab's project-scoped merge requests. Only the single-MR endpoint
//! includes the head pipeline, so share that read across all three lookups.

mod discussions;
mod jobs;

use rho_protocol::methods::PullRequestActionKind;
use std::collections::HashMap;

use serde::Deserialize;

use super::super::model::{
    Batch, BranchId, ChangeKey, CheckRun, CheckStatus, FetchPlan, Found, Mergeable, PrDetail, PrId,
    PrState, PrSummary, Review, Rollup,
};
use super::{encode, project, GitLab, ReadError, ACTIONS};

pub(super) async fn read(api: &GitLab, plan: &FetchPlan) -> Result<Batch, ReadError> {
    let mut batch = Batch::default();
    let mut requests: HashMap<PrId, Vec<&BranchId>> = HashMap::new();
    for pr in plan.links.iter().chain(&plan.details) {
        requests.entry(pr.clone()).or_default();
    }
    let mut projects: HashMap<_, Vec<_>> = HashMap::new();
    for branch in &plan.branches {
        projects.entry(&branch.repo).or_default().push(branch);
    }
    for (repo, branches) in projects {
        let path = match project(repo) {
            Ok(path) => path,
            Err(error) => {
                batch.missing.push((repo.clone(), error.to_string()));
                continue;
            }
        };
        let info = match api.get::<Project>(&path).await {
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
            match api.get::<Vec<Candidate>>(&query).await {
                Ok(Some(rows)) => match pick(rows, info.id) {
                    Ok(number) => requests
                        .entry(PrId {
                            repo: repo.clone(),
                            number,
                        })
                        .or_default()
                        .push(branch),
                    Err(found) => batch.branches.push((branch.clone(), found)),
                },
                Ok(None) => batch.failed_branches.push((
                    branch.clone(),
                    ReadError::Failed("GitLab could not list merge requests.".into()),
                )),
                Err(error) => batch.failed_branches.push((branch.clone(), error)),
            }
        }
        batch
            .default_branches
            .push((repo.clone(), info.default_branch));
    }
    for (pr, branches) in requests {
        let path = match project(&pr.repo) {
            Ok(project) => format!("{project}/merge_requests/{}", pr.number),
            Err(error) => {
                batch.failed_prs.push((pr, error));
                continue;
            }
        };
        let mr = match api.get::<MergeRequest>(&path).await {
            Ok(mr) => mr,
            Err(error @ (ReadError::SignedOut(_) | ReadError::NotInstalled(_))) => {
                return Err(error)
            }
            Err(error) => {
                for branch in branches {
                    batch.failed_branches.push((branch.clone(), error.clone()));
                }
                batch.failed_prs.push((pr, error));
                continue;
            }
        };
        let found = mr
            .as_ref()
            .map_or(Found::None, |mr| Found::Pr(Box::new(mr.summary(&pr))));
        for branch in branches {
            batch.branches.push((branch.clone(), found.clone()));
        }
        if plan.links.contains(&pr) {
            batch.links.push((pr.clone(), found.clone()));
        }
        if plan.details.contains(&pr) {
            if let (Some(mr), Found::Pr(summary)) = (mr, found) {
                match mr.detail(api, &path, *summary).await {
                    Ok(detail) => batch.details.push((pr, Some(detail))),
                    Err(error) => batch.failed_prs.push((pr, error)),
                }
            } else {
                batch.details.push((pr, None));
            }
        }
    }
    Ok(batch)
}

// GitLab's maximum page size. Read only the newest page of MRs or notes.
const PAGE: usize = 100;

#[derive(Deserialize)]
struct Project {
    id: u64,
    default_branch: Option<String>,
}

#[derive(Deserialize)]
struct Candidate {
    iid: u32,
    source_project_id: Option<u64>,
    state: State,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Opened,
    Closed,
    Merged,
    Locked,
}

fn pick(rows: Vec<Candidate>, project_id: u64) -> Result<u32, Found> {
    let count = rows.len();
    rows.into_iter()
        .filter(|row| row.source_project_id == Some(project_id))
        .min_by_key(|row| !matches!(row.state, State::Opened))
        .map(|row| row.iid)
        .ok_or(if count == PAGE {
            Found::OnlyForks(count)
        } else {
            Found::None
        })
}

#[derive(Deserialize)]
struct MergeRequest {
    #[serde(flatten)]
    policy: super::actions::MergePolicy,
    title: String,
    web_url: String,
    state: State,
    draft: bool,
    sha: Option<String>,
    created_at: String,
    updated_at: String,
    merged_at: Option<String>,
    detailed_merge_status: Option<String>,
    author: User,
    source_branch: String,
    target_branch: String,
    description: Option<String>,
    changes_count: Option<String>,
    head_pipeline: Option<Pipeline>,
    merge_user: Option<User>,
    merge_commit_sha: Option<String>,
    user_notes_count: u32,
}

#[derive(Deserialize)]
struct User {
    username: String,
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct Pipeline {
    id: Option<u64>,
    project_id: Option<u64>,
    sha: String,
    status: String,
    web_url: Option<String>,
}

impl MergeRequest {
    // A previous head's successful pipeline isn't evidence about this push.
    // Watches also count Skipped and Neutral as passes, so omit those.
    fn pipeline(&self) -> Option<(Rollup, CheckRun)> {
        let pipeline = self.head_pipeline.as_ref()?;
        if self.sha.as_ref() != Some(&pipeline.sha) || pipeline.sha.is_empty() {
            return None;
        }
        let (rollup, status) = match pipeline.status.as_str() {
            "success" => (Rollup::Passing, CheckStatus::Passed),
            "failed" => (Rollup::Failing, CheckStatus::Failed),
            "canceled" => (Rollup::Failing, CheckStatus::Cancelled),
            "running" => (Rollup::Pending, CheckStatus::Running),
            "created"
            | "waiting_for_resource"
            | "preparing"
            | "pending"
            | "manual"
            | "scheduled" => (Rollup::Pending, CheckStatus::Pending),
            _ => return None,
        };
        Some((
            rollup,
            CheckRun {
                name: "GitLab pipeline".into(),
                workflow: None,
                status,
                url: pipeline.web_url.clone(),
                required: None,
            },
        ))
    }

    fn summary(&self, pr: &PrId) -> PrSummary {
        let state = match self.state {
            State::Opened if self.draft => PrState::Draft,
            State::Opened | State::Locked => PrState::Open,
            State::Closed => PrState::Closed,
            State::Merged => PrState::Merged,
        };
        let status = self.detailed_merge_status.as_deref();
        PrSummary {
            id: pr.clone(),
            title: self.title.clone(),
            url: self.web_url.clone(),
            state,
            change: ChangeKey {
                updated_at: self.updated_at.clone(),
                head_oid: self.sha.clone().unwrap_or_default(),
                repos: Vec::new(),
                rollup: self.pipeline().map_or(Rollup::Unsaid, |(rollup, _)| rollup),
            },
            opened_at: seconds(&self.created_at),
            merged_at: self.merged_at.as_deref().and_then(seconds),
            mergeable: match status {
                Some("mergeable") if state.is_open() => Some(Mergeable::Yes),
                Some("conflict") if state.is_open() => Some(Mergeable::Conflicting),
                Some("checking" | "unchecked" | "preparing") => Some(Mergeable::Unknown),
                _ => None,
            },
            review: match status {
                Some("not_approved") => Some(Review::Required),
                Some("requested_changes") => Some(Review::ChangesRequested),
                _ => None,
            },
        }
    }

    async fn detail(
        self,
        api: &GitLab,
        path: &str,
        summary: PrSummary,
    ) -> Result<PrDetail, ReadError> {
        let methods = async {
            if summary.state == PrState::Open && summary.mergeable == Some(Mergeable::Yes) {
                self.policy.methods(api, &summary.id.repo).await
            } else {
                Vec::new()
            }
        };
        let (discussion, (checks, checks_total), merge_methods) = tokio::join!(
            discussions::read(api, path, &self),
            jobs::checks(api, &self),
            methods,
        );
        let discussions::DiscussionPosts {
            posts,
            older_posts,
            threads,
            older_threads,
        } = discussion?;
        let actions = ACTIONS
            .iter()
            .filter(|action| match action {
                PullRequestActionKind::Comment => true,
                PullRequestActionKind::Draft => summary.state == PrState::Open,
                PullRequestActionKind::Ready => summary.state == PrState::Draft,
                PullRequestActionKind::Merge => !merge_methods.is_empty(),
                _ => false,
            })
            .cloned()
            .collect();
        Ok(PrDetail {
            summary,
            author: self.author.username,
            head: self.source_branch,
            base: self.target_branch,
            body: self.description.unwrap_or_default(),
            additions: None,
            deletions: None,
            changed_files: self.changes_count.and_then(|count| count.parse().ok()),
            checks_total,
            checks,
            queued_workflows: 0,
            unread_suites: 0,
            older_posts,
            posts,
            threads,
            older_threads,
            merge_methods,
            viewer: None,
            merged_by: self.merge_user.map(|user| user.username),
            merge_commit: self.merge_commit_sha,
            actions,
            custom: Default::default(),
        })
    }
}

fn seconds(at: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|at| at.timestamp())
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
