//! Reads a pull request for people who aren't the user, as in a channel of
//! the bot: only one of a repository they were let see.
//! The forge is asked with the user's sign-in, which sees more than they may,
//! so the repository is checked before anything is asked.

use std::{collections::BTreeMap, path::PathBuf};

use rho_protocol::PullRequestDetail;
use rho_tools::tool::truncate;
use serde_json::json;

use super::{
    checkout::origin,
    inbox::{utc, PullRequestInbox},
    model::{CustomOffers, PrId, RepoId, ThreadState, Viewer},
    news::without_html_comments,
    poller::DetailError,
    registry::ForgeRegistry,
    service::Detailed,
};

/// The most bytes of one description or comment, so that a long one leaves
/// room for the rest.
//
// Of 348 comments on rho's 60 newest pull requests on 2026-12-26, the longest
// had 3,671.
const LONGEST_BODY: usize = 8 * 1024;

/// Why nothing was read, for those people: never in the words of the forge
/// or its program, which may tell of the user's machine or sign-in.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NotShared {
    #[error("Not read. Name one pull request of a project shared here, by its URL, or as #12 if one project is shared. Only a whole Git project on this machine counts. Shared here: {0}.")]
    NotHere(String),
    #[error("Couldn't find pull request {0}. It may be an issue, which can't be read here, or one the owner's account can't see.")]
    NotFound(PrId),
    #[error("The forge's rate limit is nearly used up. Try again after {}.", utc(*.0))]
    Paused(i64),
    #[error("Couldn't read {0} now. Try again later.")]
    Failed(PrId),
}

impl NotShared {
    /// Why `pr` couldn't be read.
    pub(super) fn of(error: &DetailError, pr: PrId) -> Self {
        match error {
            DetailError::Refused(_) => Self::NotFound(pr),
            DetailError::Paused(budget) => Self::Paused(budget.resets_at),
            DetailError::Failed(_) => Self::Failed(pr),
        }
    }
}

impl PullRequestInbox {
    /// The pull request `target` names, read now, if it is in the `origin`
    /// of one of `projects`, the folders that may be told of.
    pub(crate) async fn read_shared(
        &self,
        target: &str,
        projects: &[PathBuf],
        now: u64,
    ) -> Result<String, NotShared> {
        let pr = shared(&self.shared.forges, target, projects).await?;
        match self.shared.read_detail(&pr, now).await {
            Ok(read) => Ok(text(read)),
            Err(error) => Err(NotShared::of(&error, pr)),
        }
    }
}

/// The one pull request `target` names in the `origin`s of `projects`.
pub(super) async fn shared(
    forges: &ForgeRegistry,
    target: &str,
    projects: &[PathBuf],
) -> Result<PrId, NotShared> {
    let mut named = BTreeMap::new();
    for project in projects {
        let Ok(Some(repo)) = origin(forges, project).await else {
            continue;
        };
        let Ok(forge) = forges.reading(&repo.host).await else {
            tracing::warn!(
                host = repo.host,
                "no forge reads a shared project's pull requests"
            );
            continue;
        };
        // As it is, then as one of this repository's.
        let number = [None, Some(&repo)]
            .into_iter()
            .filter_map(|origin| forge.reference(target, origin).ok())
            .find(|named| same(&named.pr.repo, &repo))
            .map(|named| named.pr.number);
        // Two checkouts of a repository are one.
        let name = format!("{}/{}/{}", repo.host, repo.owner, repo.name);
        named.insert(name.to_lowercase(), (repo, number));
    }
    let shared = named.keys().cloned().collect::<Vec<_>>().join(", ");
    let mut found = named.into_values().filter_map(|(repo, number)| {
        Some(PrId {
            repo,
            number: number?,
        })
    });
    match (found.next(), found.next()) {
        (Some(pr), None) => Ok(pr),
        _ if shared.is_empty() => Err(NotShared::NotHere("none".to_owned())),
        _ => Err(NotShared::NotHere(shared)),
    }
}

/// Forges take a repository's name in any case.
fn same(one: &RepoId, other: &RepoId) -> bool {
    one.host == other.host
        && one.owner.eq_ignore_ascii_case(&other.owner)
        && one.name.eq_ignore_ascii_case(&other.name)
}

/// `read` for a model, as clients get it, less what is the user's, what not
/// everyone who can read the page sees, and what is settled.
fn text(mut read: Detailed) -> String {
    let detail = &mut read.detail;
    // Whose sign-in read it, and what that may do.
    detail.viewer = Viewer::Unavailable;
    detail.actions.clear();
    detail.custom = CustomOffers::default();
    detail.posts.retain(|post| !post.restricted);
    let threads = &mut detail.threads;
    threads.retain_mut(|thread| {
        thread.comments.retain(|post| !post.restricted);
        thread.state != ThreadState::Resolved && !thread.comments.is_empty()
    });
    let on_lines = threads.iter_mut().flat_map(|thread| &mut thread.comments);
    let posts = detail.posts.iter_mut().chain(on_lines).map(|post| {
        post.avatar_url = None;
        &mut post.body
    });
    for body in posts.chain([&mut detail.body]) {
        *body = truncate(without_html_comments(body), LONGEST_BODY);
    }
    // Clients don't get these, without which checks may look finished.
    let (queued, unread) = (detail.queued_workflows, detail.unread_suites);
    let sent = json!(PullRequestDetail::from(&read));
    format!("Workflows still to start: {queued}. Check suites not read: {unread}.\n{sent}")
}

#[cfg(test)]
#[path = "shared_read_tests.rs"]
mod tests;
