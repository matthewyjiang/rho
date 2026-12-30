//! Native GitLab.com provider. The registry chooses the host, never a checkout.

mod actions;
mod client;
mod operations;
mod read;

use std::sync::Arc;

use futures_util::future::BoxFuture;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use rho_protocol::{
    methods::{
        ForgeKind, ForgePullRequestAction, ForgeSource, ForgeState, GhAccount, GhAuth, HostPath,
        ListedForge, PullRequestActionKind, PullRequestId,
    },
    ErrorCode, RpcError,
};
use serde::Deserialize;
use tokio::time::timeout_at;

use super::{
    checkout::RESOLVES_AT_ONCE,
    forge::{Forge, ForgeListing, ForgeLogin, MachineForge},
    gh::{ReadError, DEADLINE},
    model::{Batch, FetchPlan, PrId, RepoId},
    target::{number_of, page, split_url, Named},
    Changes,
};
use rho_host_process::user_login::UserLogin;

use client::{program, GitLab};

pub(super) const GITLAB: &str = "gitlab.com";
const ACTIONS: [PullRequestActionKind; 4] = [
    PullRequestActionKind::Comment,
    PullRequestActionKind::Draft,
    PullRequestActionKind::Ready,
    PullRequestActionKind::Merge,
];

pub(super) struct GitLabForge(pub(super) Arc<UserLogin>);

fn encode(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}

fn project(repo: &RepoId) -> Result<String, ReadError> {
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && !part.contains(['/', '\\'])
            && !part.chars().any(char::is_control)
    };
    if repo.host != GITLAB || !repo.owner.split('/').all(valid) || !valid(&repo.name) {
        return Err(ReadError::Failed("Invalid GitLab project path.".into()));
    }
    Ok(format!(
        "projects/{}",
        encode(&format!("{}/{}", repo.owner, repo.name))
    ))
}

fn timed_out() -> ReadError {
    ReadError::Failed(format!(
        "GitLab did not answer within {} seconds.",
        DEADLINE.as_secs()
    ))
}

fn failed(error: ReadError) -> RpcError {
    RpcError::new(ErrorCode::HostCallFailed, error.to_string())
}

#[derive(Clone, Deserialize)]
struct User {
    username: String,
}

const GITLAB_FORMS: &str =
    "Give the merge request's URL, group/project!number, !number or #number.";

fn gitlab_url(target: &str, host: String, path: &str) -> Option<Named> {
    page(target)?;
    let path = path.split('#').next()?;
    let (project, tail) = path.split_once("/-/merge_requests/")?;
    gitlab(RepoId::nested(host, project)?, tail.split('/').next()?)
}

/// Use the same canonical link for a tab, shorthand or remote. Only GitLab
/// path components can go into the link, never URL delimiters or dot paths.
fn gitlab(repo: RepoId, number: &str) -> Option<Named> {
    let number = number_of(number)?;
    let RepoId { host, owner, name } = &repo;
    for part in owner.split('/').chain([name.as_str()]) {
        if matches!(part, "" | "." | ".." | "-")
            || !part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        {
            return None;
        }
    }
    let url = format!("https://{host}/{owner}/{name}/-/merge_requests/{number}");
    Some(Named {
        pr: PrId { repo, number },
        url,
    })
}

impl Forge for GitLabForge {
    fn reference(&self, text: &str, origin: Option<&RepoId>) -> Result<Named, &'static str> {
        let Some(origin) = origin else {
            return split_url(text)
                .and_then(|(host, path)| gitlab_url(text, host, path))
                .ok_or(GITLAB_FORMS);
        };
        let (path, number) = text.split_once(['!', '#']).unwrap_or(("", text));
        let repo = if path.is_empty() {
            origin.clone()
        } else {
            RepoId::nested(origin.host.clone(), path).ok_or(GITLAB_FORMS)?
        };
        gitlab(repo, number).ok_or(GITLAB_FORMS)
    }

    fn repository(&self, url: &str) -> Option<RepoId> {
        RepoId::from_url_nested(url)
    }

    /// The reads that run at once: all of one read share a deadline, so more
    /// would fail for those before them.
    fn split(&self, plan: FetchPlan) -> Vec<FetchPlan> {
        plan.chunks(RESOLVES_AT_ONCE)
    }

    fn read<'a>(
        &'a self,
        host: &'a str,
        plan: &'a FetchPlan,
    ) -> BoxFuture<'a, Result<Batch, ReadError>> {
        Box::pin(async move {
            if host != GITLAB {
                return Err(ReadError::NoForge(super::registry::no_forge(host)));
            }
            let (env, _) = self
                .0
                .environment_finding(|env| program(env).is_some())
                .await;
            let api = GitLab::new(env)?;
            read::read(&api, plan).await
        })
    }
    fn signed_in<'a>(&'a self, _host: &'a str) -> BoxFuture<'a, Result<bool, ReadError>> {
        // Never extend trust to other hosts based on glab credentials.
        Box::pin(std::future::ready(Ok(false)))
    }
}

impl MachineForge for GitLabForge {
    fn act<'a>(
        &'a self,
        login: &'a ForgeLogin,
        pr: &'a PullRequestId,
        action: ForgePullRequestAction,
        _seen: Option<String>,
    ) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            let api = GitLab::new(login.environment.clone()).map_err(failed)?;
            operations::act(&api, &PrId::from(pr), action)
                .await
                .map_err(failed)
        })
    }
    fn diff<'a>(
        &'a self,
        login: &'a ForgeLogin,
        pr: &'a PullRequestId,
        limit: u64,
    ) -> BoxFuture<'a, Result<Option<Changes>, RpcError>> {
        Box::pin(async move {
            let api = GitLab::new(login.environment.clone()).map_err(failed)?;
            operations::diff(&api, &PrId::from(pr), limit)
                .await
                .map(Some)
                .map_err(failed)
        })
    }
    fn list<'a>(
        &'a self,
        listing: &'a ForgeListing<'_>,
        host: &'a str,
        source: ForgeSource,
    ) -> BoxFuture<'a, ListedForge> {
        Box::pin(async move {
            let listed = |state| {
                ListedForge::new(
                    host,
                    "GitLab",
                    ForgeKind::Adapter {
                        program: HostPath::new("glab"),
                    },
                    source,
                    state,
                )
            };
            let Ok(api) = GitLab::new(listing.environment.clone()) else {
                return listed(ForgeState::Missing);
            };
            let result = timeout_at(listing.deadline, api.get::<User>("user"))
                .await
                .unwrap_or_else(|_| Err(timed_out()));
            let account = match result {
                Ok(Some(user)) => {
                    GhAccount::new(host, user.username, /*active*/ true, GhAuth::SignedIn)
                }
                Err(ReadError::SignedOut(why)) => {
                    GhAccount::new(host, "", /*active*/ true, GhAuth::Refused { why })
                }
                Err(error) => {
                    return listed(ForgeState::Broken {
                        why: error.to_string(),
                    })
                }
                Ok(None) => {
                    return listed(ForgeState::Broken {
                        why: "GitLab could not find the current account.".into(),
                    })
                }
            };
            listed(ForgeState::Ready { version: None })
                .with_accounts(vec![account])
                .with_actions(ACTIONS.to_vec())
        })
    }
}

#[cfg(all(test, unix))]
#[path = "gitlab_tests.rs"]
mod tests;
