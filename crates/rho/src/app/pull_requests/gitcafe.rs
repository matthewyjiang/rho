//! GitCafe's read-only REST provider. Public repositories need no login.

use std::{collections::HashMap, sync::Arc};
use tokio::time::{timeout_at, Instant};

use futures_util::{
    future::{join_all, BoxFuture},
    FutureExt,
};
use reqwest::{Client, RequestBuilder, StatusCode};
use rho_protocol::{
    methods::{
        ForgeKind, ForgePullRequestAction, ForgeSource, ForgeState, HostPath, ListedForge,
        PullRequestId,
    },
    ErrorCode, RpcError,
};
use serde::{de::DeserializeOwned, Deserialize};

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
use crate::daemon::user_login::UserLogin;

pub(super) const GITCAFE: &str = "git.cafe";
pub(super) struct GitCafeForge(pub(super) Arc<UserLogin>);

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
            url: id.url(),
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

struct Api<'a> {
    client: Client,
    token: Option<&'a str>,
}

impl Api<'_> {
    fn request(&self, repo: &RepoId, suffix: &str) -> Result<RequestBuilder, ReadError> {
        let valid = |part: &str| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        };
        if repo.host != GITCAFE || !valid(&repo.owner) || !valid(&repo.name) {
            return Err(ReadError::Failed("Invalid GitCafe repository.".into()));
        }
        let request = self.client.get(format!(
            "https://git.cafe/api/repos/{}/{}{suffix}",
            repo.owner, repo.name
        ));
        Ok(match self.token {
            Some(token) => request.bearer_auth(token),
            None => request,
        })
    }

    async fn default_branch(&self, repo: &RepoId) -> Result<String, ReadError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Repository {
            default_branch: String,
        }
        get::<Repository>(self.request(repo, "")?)
            .await?
            .map(|repo| repo.default_branch)
            .ok_or_else(|| ReadError::Failed("Check repository access and GITCAFE_TOKEN.".into()))
    }

    async fn branch(&self, branch: &BranchId, default: &str) -> Result<Found, ReadError> {
        #[derive(Deserialize)]
        struct Page {
            items: Vec<Pull>,
        }
        let Some(name) = branch.head.branch().filter(|name| *name != default) else {
            return Ok(Found::None);
        };
        // The list omits source repository identity. Exclude forks on the server.
        let names = serde_json::json!([name]).to_string();
        for state in [Some("open"), None] {
            let request = self.request(&branch.repo, "/pulls")?.query(&[
                ("sourceBranches", names.as_str()),
                ("crossForkValues", "[false]"),
                ("sort", "newest"),
                ("limit", "1"),
            ]);
            let request = if let Some(state) = state {
                request.query(&[("state", state)])
            } else {
                request
            };
            let page = get::<Page>(request).await?.ok_or_else(|| {
                ReadError::Failed("Check repository access and GITCAFE_TOKEN.".into())
            })?;
            if let Some(pr) = page.items.first() {
                if pr.source_branch != name || pr.number == 0 {
                    return Err(invalid());
                }
                return Ok(Found::Pr(Box::new(pr.summary(&branch.repo))));
            }
        }
        Ok(Found::None)
    }

    async fn pull(&self, id: &PrId) -> Result<Option<Pull>, ReadError> {
        let pr = get::<Pull>(self.request(&id.repo, &format!("/pulls/{}", id.number))?).await?;
        if pr.as_ref().is_some_and(|pr| pr.number != id.number) {
            return Err(invalid());
        }
        Ok(pr)
    }
}

fn invalid() -> ReadError {
    ReadError::Failed("Unexpected GitCafe response.".into())
}

async fn get<T: DeserializeOwned>(request: RequestBuilder) -> Result<Option<T>, ReadError> {
    let unavailable = |_| ReadError::Failed("Could not reach GitCafe.".into());
    let mut response = request.send().await.map_err(unavailable)?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Ok(None),
        StatusCode::UNAUTHORIZED => {
            return Err(ReadError::Adapter(AdapterFailed {
                kind: FailedAs::SignedOut,
                message: "Check GITCAFE_TOKEN on the daemon machine.".into(),
            }))
        }
        status => {
            return Err(ReadError::Failed(format!(
                "GitCafe returned HTTP {status}."
            )))
        }
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
        let size = body.len() + chunk.len();
        if size > ANSWER_MAX_BYTES {
            return Err(ReadError::Failed(format!(
                "GitCafe returned at least {size} bytes (limit {ANSWER_MAX_BYTES})."
            )));
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|_| invalid())
}

impl Forge for GitCafeForge {
    fn reference(
        &self,
        text: &str,
        origin: Option<&RepoId>,
    ) -> Result<super::target::Named, &'static str> {
        let pr = PrId::parse(text, origin)?;
        Ok(super::target::Named { url: pr.url(), pr })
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
            if host != GITCAFE {
                return Err(ReadError::NoForge(super::registry::no_forge(host)));
            }
            let env = self.0.environment().await;
            let token = env
                .iter()
                .find(|(key, _)| {
                    *key == "GITCAFE_TOKEN"
                        || (cfg!(windows) && key.eq_ignore_ascii_case("GITCAFE_TOKEN"))
                })
                .map(|(_, value)| value)
                .filter(|value| !value.is_empty());
            let api = Api {
                client: crate::web_client::no_redirect_builder()
                    .build()
                    .map_err(|_| {
                        ReadError::Failed("Could not start GitCafe HTTP client.".into())
                    })?,
                token,
            };
            Ok(read(&api, plan).await)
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
            "GitCafe did not answer within {} seconds.",
            DEADLINE.as_secs()
        ))
    })?
}

async fn read(api: &Api<'_>, plan: &FetchPlan) -> Batch {
    let started = Instant::now();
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
#[path = "gitcafe_tests.rs"]
mod tests;

impl MachineForge for GitCafeForge {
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
                "GitCafe is read-only.",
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
        _listing: &'a ForgeListing<'_>,
        host: &'a str,
        source: ForgeSource,
    ) -> BoxFuture<'a, ListedForge> {
        Box::pin(async move {
            ListedForge::new(
                host,
                "GitCafe",
                ForgeKind::Adapter {
                    program: HostPath::new("rho"),
                },
                source,
                ForgeState::Ready { version: None },
            )
        })
    }
}
