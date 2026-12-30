//! Read-only PR tracking via cafe and tea, using each CLI's saved login.
mod client;
mod tea;
use client::Api;

use std::{collections::HashMap, sync::Arc};
use tokio::time::{timeout_at, Instant};

use futures_util::{
    future::{join_all, BoxFuture},
    FutureExt,
};

use rho_protocol::{
    methods::{
        ForgeKind, ForgePullRequestAction, ForgeSource, ForgeState, GhAccount, GhAuth, HostPath,
        ListedForge, PullRequestId,
    },
    ErrorCode, RpcError,
};
use serde::Deserialize;

use super::{
    adapter::{
        run::{AdapterFailed, FailedAs, ANSWER_MAX_BYTES},
        SLOW_FAILURE,
    },
    checkout::RESOLVES_AT_ONCE,
    forge::{Forge, ForgeListing, ForgeLogin, MachineForge},
    gh::{ReadError, DEADLINE},
    model::{
        Batch, BranchId, ChangeKey, FetchPlan, Found, PrDetail, PrId, PrState, PrSummary, RepoId,
        Rollup, Viewer,
    },
    Changes,
};
use rho_host_process::user_login::UserLogin;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Site {
    GitCafe,
    Gitea,
    Codeberg,
}
impl Site {
    pub(super) fn host(self) -> &'static str {
        match self {
            Self::GitCafe => "git.cafe",
            Self::Gitea => "gitea.com",
            Self::Codeberg => "codeberg.org",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::GitCafe => "GitCafe",
            Self::Gitea => "Gitea",
            Self::Codeberg => "Forgejo",
        }
    }
    fn program(self) -> &'static str {
        match self {
            Self::GitCafe => "cafe",
            Self::Gitea | Self::Codeberg => "tea",
        }
    }
    fn login_help(self) -> &'static str {
        match self {
            Self::GitCafe => "Run `cafe auth login` on the daemon machine.",
            Self::Gitea => "Run `tea login add` for https://gitea.com on the daemon machine.",
            Self::Codeberg => "Run `tea login add` for https://codeberg.org on the daemon machine.",
        }
    }
    fn signed_out(self) -> ReadError {
        ReadError::Adapter(AdapterFailed {
            kind: FailedAs::SignedOut,
            message: self.login_help().into(),
        })
    }
    fn invalid(self) -> ReadError {
        ReadError::Failed(format!("Unexpected response from {}.", self.program()))
    }
}
pub(super) struct CliForge(pub(super) Site, pub(super) Arc<UserLogin>);
fn page(id: &PrId) -> String {
    if id.repo.host == Site::GitCafe.host() {
        id.url()
    } else {
        let RepoId { host, owner, name } = &id.repo;
        format!("https://{host}/{owner}/{name}/pulls/{}", id.number)
    }
}

#[derive(Deserialize)]
struct Author {
    login: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Open,
    Merged,
    Closed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    number: u32,
    title: String,
    state: State,
    draft: bool,
    created_at: String,
    updated_at: String,
    merged_at: Option<String>,
    head_oid: Option<String>,
    author: Option<Author>,
    source_branch: String,
    target_branch: String,
    description: Option<String>,
    additions: Option<u32>,
    deletions: Option<u32>,
    changed_files: Option<u32>,
    merge_result_oid: Option<String>,
}

fn seconds(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|at| at.timestamp())
}

impl Pull {
    fn summary(&self, repo: &RepoId) -> PrSummary {
        let id = PrId {
            repo: repo.clone(),
            number: self.number,
        };
        PrSummary {
            url: page(&id),
            id,
            title: self.title.clone(),
            state: match self.state {
                State::Open if self.draft => PrState::Draft,
                State::Open => PrState::Open,
                State::Merged => PrState::Merged,
                State::Closed => PrState::Closed,
            },
            change: ChangeKey {
                updated_at: self.updated_at.clone(),
                head_oid: self.head_oid.clone().unwrap_or_default(),
                repos: Vec::new(),
                rollup: Rollup::Unsaid,
            },
            opened_at: seconds(&self.created_at),
            merged_at: self.merged_at.as_deref().and_then(seconds),
            mergeable: None,
            review: None,
        }
    }

    fn detail(self, repo: &RepoId) -> PrDetail {
        PrDetail {
            summary: self.summary(repo),
            author: self.author.map(|author| author.login).unwrap_or_default(),
            head: self.source_branch,
            base: self.target_branch,
            body: self.description.unwrap_or_default(),
            additions: self.additions,
            deletions: self.deletions,
            changed_files: self.changed_files,
            merge_commit: self.merge_result_oid,
            merged_by: None,
            viewer: Viewer::Unspecified,
            checks: Vec::new(),
            checks_total: 0,
            queued_workflows: 0,
            unread_suites: 0,
            posts: Vec::new(),
            older_posts: 0,
            threads: Vec::new(),
            older_threads: 0,
            merge_methods: Vec::new(),
            actions: Vec::new(),
            custom: Default::default(),
        }
    }
}

impl Api {
    async fn default_branch(&self, repo: &RepoId) -> Result<String, ReadError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Repository {
            #[serde(alias = "default_branch")]
            default_branch: String,
        }
        self.get::<Repository>(repo, "")
            .await?
            .map(|repo| repo.default_branch)
            .ok_or_else(|| ReadError::Failed("Check repository access on the forge.".into()))
    }

    async fn branch(&self, branch: &BranchId, default: &str) -> Result<Found, ReadError> {
        #[derive(Deserialize)]
        struct Page {
            items: Vec<Pull>,
        }
        let Some(name) = branch.head.branch().filter(|name| *name != default) else {
            return Ok(Found::None);
        };
        if self.site() != Site::GitCafe {
            return tea::branch(self, &branch.repo, name).await;
        }
        // The list omits source repository identity. Exclude forks on the server.
        let names = serde_json::json!([name]).to_string();
        for state in [Some("open"), None] {
            let path = {
                let mut query = url::form_urlencoded::Serializer::new(String::new());
                query
                    .append_pair("sourceBranches", &names)
                    .append_pair("crossForkValues", "[false]")
                    .append_pair("sort", "newest")
                    .append_pair("limit", "1");
                if let Some(state) = state {
                    query.append_pair("state", state);
                }
                format!("/pulls?{}", query.finish())
            };
            let page = self
                .get::<Page>(&branch.repo, &path)
                .await?
                .ok_or_else(|| ReadError::Failed("Check repository access on the forge.".into()))?;
            if let Some(pr) = page.items.first() {
                if pr.source_branch != name || pr.number == 0 {
                    return Err(self.site().invalid());
                }
                return Ok(Found::Pr(Box::new(pr.summary(&branch.repo))));
            }
        }
        Ok(Found::None)
    }

    async fn pull(&self, id: &PrId) -> Result<Option<Pull>, ReadError> {
        let pr = match self.site() {
            Site::GitCafe => {
                self.get::<Pull>(&id.repo, &format!("/pulls/{}", id.number))
                    .await?
            }
            Site::Gitea | Site::Codeberg => tea::pull(self, id).await?,
        };
        if pr.as_ref().is_some_and(|pr| pr.number != id.number) {
            return Err(self.site().invalid());
        }
        Ok(pr)
    }
}

impl Forge for CliForge {
    fn reference(
        &self,
        text: &str,
        origin: Option<&RepoId>,
    ) -> Result<super::target::Named, &'static str> {
        let pr = match (self.0, origin) {
            (Site::Gitea | Site::Codeberg, None) => {
                super::target::adapter_url(text)
                    .ok_or("Give the pull request URL.")?
                    .pr
            }
            _ => PrId::parse(text, origin)?,
        };
        Ok(super::target::Named { url: page(&pr), pr })
    }

    fn split(&self, plan: FetchPlan) -> Vec<FetchPlan> {
        plan.chunks(RESOLVES_AT_ONCE)
    }

    fn read<'a>(
        &'a self,
        host: &'a str,
        plan: &'a FetchPlan,
    ) -> BoxFuture<'a, Result<Batch, ReadError>> {
        Box::pin(async move {
            if host != self.0.host() {
                return Err(ReadError::NoForge(super::registry::no_forge(host)));
            }
            let (env, _) = self
                .1
                .environment_finding(|env| client::program(self.0, env).is_some())
                .await;
            let started = Instant::now();
            match lookup(started + DEADLINE, Api::new(self.0, env)).await {
                Ok(api) => Ok(read(&api, plan, started).await),
                Err(error) if error.definite().is_none() && started.elapsed() >= SLOW_FAILURE => {
                    Ok(Batch {
                        failed_branches: plan
                            .branches
                            .iter()
                            .cloned()
                            .map(|branch| (branch, error.clone()))
                            .collect(),
                        failed_prs: plan
                            .links
                            .iter()
                            .chain(&plan.details)
                            .cloned()
                            .map(|id| (id, error.clone()))
                            .collect(),
                        out_of_reach: Some(error),
                        ..Batch::default()
                    })
                }
                Err(error) => Err(error),
            }
        })
    }

    fn signed_in<'a>(&'a self, _host: &'a str) -> BoxFuture<'a, Result<bool, ReadError>> {
        Box::pin(std::future::ready(Ok(false)))
    }
}

async fn lookup<T>(
    end: Instant,
    request: impl std::future::Future<Output = Result<T, ReadError>>,
) -> Result<T, ReadError> {
    timeout_at(end, request).await.map_err(|_| {
        ReadError::Failed(format!(
            "The forge did not answer within {} seconds.",
            DEADLINE.as_secs()
        ))
    })?
}

async fn read(api: &Api, plan: &FetchPlan, started: Instant) -> Batch {
    let end = started + DEADLINE;
    let mut batch = Batch::default();
    let mut defaults = HashMap::new();
    let mut branches = Vec::new();
    for branch in &plan.branches {
        let default = defaults
            .entry(&branch.repo)
            .or_insert_with(|| lookup(end, api.default_branch(&branch.repo)).shared())
            .clone();
        branches.push(async move {
            let answer = match default.await {
                Ok(name) => lookup(end, api.branch(branch, &name)).await,
                Err(error) => Err(error),
            };
            (branch, answer)
        });
    }
    let pulls = plan
        .links
        .iter()
        .chain(plan.details.iter().filter(|id| !plan.links.contains(id)))
        .map(|id| async move { (id, lookup(end, api.pull(id)).await) })
        .collect::<Vec<_>>();
    let (branches, pulls) = tokio::join!(join_all(branches), join_all(pulls));
    for (repo, default) in defaults {
        if let Ok(name) = default.await {
            batch.default_branches.push((repo.clone(), Some(name)));
        }
    }
    for (branch, answer) in branches {
        match answer {
            Ok(found) => batch.branches.push((branch.clone(), found)),
            Err(error) => batch.failed_branches.push((branch.clone(), error)),
        }
    }
    for (id, answer) in pulls {
        match answer {
            Err(error) => batch.failed_prs.push((id.clone(), error)),
            Ok(pr) => {
                if plan.links.contains(id) {
                    let found = pr
                        .as_ref()
                        .map_or(Found::None, |pr| Found::Pr(Box::new(pr.summary(&id.repo))));
                    batch.links.push((id.clone(), found));
                }
                if plan.details.contains(id) {
                    batch
                        .details
                        .push((id.clone(), pr.map(|pr| pr.detail(&id.repo))));
                }
            }
        }
    }
    if batch.default_branches.is_empty()
        && batch.links.is_empty()
        && batch.details.is_empty()
        && started.elapsed() >= SLOW_FAILURE
    {
        batch.out_of_reach = batch
            .failed_prs
            .iter()
            .map(|(_, error)| error)
            .chain(batch.failed_branches.iter().map(|(_, error)| error))
            .next()
            .cloned();
    }
    batch
}

#[cfg(test)]
#[path = "cli_forge_tests.rs"]
mod tests;

impl MachineForge for CliForge {
    fn act<'a>(
        &'a self,
        _login: &'a ForgeLogin,
        _pr: &'a PullRequestId,
        _action: ForgePullRequestAction,
        _seen: Option<String>,
    ) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async {
            Err(RpcError::new(
                ErrorCode::HostCallFailed,
                "This forge is read-only.",
            ))
        })
    }

    fn diff<'a>(
        &'a self,
        _login: &'a ForgeLogin,
        _pr: &'a PullRequestId,
        _limit: u64,
    ) -> BoxFuture<'a, Result<Option<Changes>, RpcError>> {
        Box::pin(async { Ok(None) })
    }

    fn list<'a>(
        &'a self,
        listing: &'a ForgeListing<'_>,
        host: &'a str,
        source: ForgeSource,
    ) -> BoxFuture<'a, ListedForge> {
        Box::pin(async move {
            let site = self.0;
            let listed = |state| {
                ListedForge::new(
                    host,
                    site.name(),
                    ForgeKind::Adapter {
                        program: HostPath::new(site.program()),
                    },
                    source,
                    state,
                )
            };
            if client::program(site, listing.environment).is_none() {
                return listed(ForgeState::Missing);
            }
            let result = lookup(listing.deadline, async {
                Api::new(site, listing.environment.clone())
                    .await?
                    .account()
                    .await
            })
            .await;
            let account = match result {
                Ok(login) => GhAccount::new(host, login, /*active*/ true, GhAuth::SignedIn),
                Err(ReadError::Adapter(AdapterFailed {
                    kind: FailedAs::SignedOut,
                    message,
                })) => GhAccount::new(
                    host,
                    "",
                    /*active*/ true,
                    GhAuth::Refused { why: message },
                ),
                Err(error) => {
                    return listed(ForgeState::Broken {
                        why: error.to_string(),
                    })
                }
            };
            listed(ForgeState::Ready { version: None }).with_accounts(vec![account])
        })
    }
}
