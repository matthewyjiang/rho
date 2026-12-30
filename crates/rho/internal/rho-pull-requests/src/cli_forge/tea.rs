//! Gitea and Forgejo share the v1 pull request response.

use serde::Deserialize;

use super::{Api, Author, Found, Pull, ReadError, RepoId, State};

#[derive(Deserialize)]
struct Branch {
    #[serde(rename = "ref")]
    name: String,
    sha: Option<String>,
    repo_id: Option<u64>,
}

#[derive(Deserialize)]
struct TeaPull {
    number: u32,
    title: String,
    state: State,
    merged: bool,
    #[serde(default)]
    draft: bool,
    created_at: String,
    updated_at: String,
    merged_at: Option<String>,
    user: Option<Author>,
    head: Branch,
    base: Branch,
    body: Option<String>,
    additions: Option<u32>,
    deletions: Option<u32>,
    changed_files: Option<u32>,
    merge_commit_sha: Option<String>,
}

impl TeaPull {
    fn into_pull(self) -> Pull {
        Pull {
            number: self.number,
            title: self.title,
            state: if self.merged {
                State::Merged
            } else {
                self.state
            },
            draft: self.draft,
            created_at: self.created_at,
            updated_at: self.updated_at,
            merged_at: self.merged_at,
            head_oid: self.head.sha,
            author: self.user,
            source_branch: self.head.name,
            target_branch: self.base.name,
            description: self.body,
            additions: self.additions,
            deletions: self.deletions,
            changed_files: self.changed_files,
            merge_result_oid: self.merge_commit_sha,
        }
    }
}

pub(super) async fn pull(api: &Api, id: &super::PrId) -> Result<Option<Pull>, ReadError> {
    Ok(api
        .get::<TeaPull>(&id.repo, &format!("/pulls/{}", id.number))
        .await?
        .map(TeaPull::into_pull))
}

pub(super) async fn branch(api: &Api, repo: &RepoId, name: &str) -> Result<Found, ReadError> {
    discover(repo, name, |suffix| async move {
        api.get(repo, &suffix).await?.ok_or_else(|| {
            ReadError::Failed("Cannot list pull requests. Check repository access.".into())
        })
    })
    .await
}

async fn discover<F>(
    repo: &RepoId,
    name: &str,
    mut list: impl FnMut(String) -> F,
) -> Result<Found, ReadError>
where
    F: std::future::Future<Output = Result<Vec<TeaPull>, ReadError>>,
{
    // Both hosts advertise max_response_items=50. Allow one continuation per
    // state, not an unbounded sequence of CLI launches on every branch poll.
    const PAGE_SIZE: usize = 50;
    const PAGES: usize = 2;
    // Forgejo filters by head. Gitea ignores it, so check every result locally.
    let head: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
    for state in ["open", "closed"] {
        for page in 1..=PAGES {
            // Both APIs default to newest first.
            let pulls = list(format!(
                "/pulls?state={state}&head={head}&limit={PAGE_SIZE}&page={page}"
            ))
            .await?;
            let last = pulls.len() < PAGE_SIZE;
            if let Some(pr) = pulls.into_iter().find(|pr| {
                pr.head.name == name
                    && matches!(pr.head.repo_id, Some(id) if id != 0 && Some(id) == pr.base.repo_id)
            }) {
                return Ok(Found::Pr(Box::new(pr.into_pull().summary(repo))));
            }
            if last {
                break;
            }
            if page == PAGES {
                return Err(ReadError::Failed(format!(
                    "Incomplete {state} pull request lookup: page limit {PAGES} reached; page {} needed.",
                    page + 1
                )));
            }
        }
    }
    Ok(Found::None)
}

#[cfg(test)]
#[path = "tea_tests.rs"]
mod tests;
