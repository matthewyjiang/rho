//! The pull requests of a session as `/pr` goes through them, and why there
//! is none or one could not be read.

use rho_protocol::{
    BranchLookup, BranchPullRequest, HostPath, LinkedPullRequest, PullRequestId,
    PullRequestSummary, PullRequestTrouble, SessionPullRequests,
};

use super::super::pull_request_set::{branches, found, found_in_repos, is_looking};

/// Where a session has the branch of a pull request checked out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Checkout<'a> {
    /// In its folder.
    Folder,
    /// In this repository its folder holds.
    Repo(&'a HostPath),
}

/// One of a session's pull requests: of a branch it has checked out, or
/// linked to it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Listed<'a> {
    pub(super) id: &'a PullRequestId,
    pub(super) url: &'a str,
    /// Absent before the daemon first read it.
    pub(super) summary: Option<&'a PullRequestSummary>,
    /// Absent for one that is only linked.
    pub(super) checkout: Option<Checkout<'a>>,
    /// Absent for one that is only checked out.
    pub(super) link: Option<&'a LinkedPullRequest>,
    /// Why the summary may be out of date, or absent.
    pub(super) trouble: Option<&'a PullRequestTrouble>,
}

/// The branch's pull request, then the linked ones in the order linked, then
/// those of the repositories the folder holds, each once.
pub(super) fn listed(set: &SessionPullRequests) -> Vec<Listed<'_>> {
    let in_folder = set.branch.as_ref().and_then(|branch| {
        let summary = found(branch)?;
        Some(checked_out(set, Checkout::Folder, branch, summary))
    });
    let in_repos: Vec<_> = found_in_repos(set)
        .map(|(folder, branch, summary)| checked_out(set, Checkout::Repo(folder), branch, summary))
        .collect();
    let linked = set.linked.iter().map(|link| {
        let in_repo = in_repos.iter().find(|one| *one.id == link.id);
        in_repo.copied().unwrap_or(Listed {
            id: &link.id,
            url: &link.url,
            summary: link.summary.as_ref(),
            checkout: None,
            link: Some(link),
            trouble: link.trouble.as_ref(),
        })
    });
    let mut all: Vec<Listed<'_>> = Vec::new();
    let in_order = in_folder.into_iter().chain(linked);
    for one in in_order.chain(in_repos.iter().copied()) {
        if all.iter().all(|known| known.id != one.id) {
            all.push(one);
        }
    }
    all
}

/// The pull request `summary` that the lookup of `branch`, in `checkout`,
/// found.
fn checked_out<'a>(
    set: &'a SessionPullRequests,
    checkout: Checkout<'a>,
    branch: &'a BranchPullRequest,
    summary: &'a PullRequestSummary,
) -> Listed<'a> {
    let link = set.link(&summary.id);
    let of_link = link.and_then(|link| link.trouble.as_ref());
    Listed {
        id: &summary.id,
        url: &summary.url,
        summary: Some(summary),
        checkout: Some(checkout),
        link,
        trouble: of_link.or(branch.trouble.as_ref()),
    }
}

/// What to say in place of a pull request when `set` has none.
pub(super) fn none_text(set: &SessionPullRequests, now: i64) -> String {
    let branch = match &set.branch {
        Some(branch) if !is_looking(set) => branch,
        _ => return "Loading".to_owned(),
    };
    if let Some(trouble) = branches(set).find_map(|branch| branch.trouble.as_ref()) {
        return format!(
            "could not look for a pull request: {}",
            trouble_text(trouble, now)
        );
    }
    let name = branch.branch.as_deref().unwrap_or("this branch");
    match &branch.lookup {
        BranchLookup::NotGit if set.repos_cut_short => {
            "No pull request: could not read all of this folder".to_owned()
        }
        BranchLookup::NotGit if !set.repos.is_empty() => {
            "No pull request in this folder's repositories".to_owned()
        }
        BranchLookup::NotGit => "No pull request: not a git repository".to_owned(),
        BranchLookup::Detached { .. } => "No pull request: not on a branch".to_owned(),
        BranchLookup::NoForge => "No pull request: no forge for this repository".to_owned(),
        BranchLookup::OnlyForks { .. } => format!("Only pull requests from forks for {name}"),
        // `Unknown`, or a lookup a newer daemon sends, found none either.
        _ => format!("No pull request for {name}"),
    }
}

/// Why the daemon could not read, for people. `now` is in unix seconds.
pub(super) fn trouble_text(trouble: &PullRequestTrouble, now: i64) -> String {
    match trouble {
        PullRequestTrouble::NotInstalled { host } => {
            format!("the program for {host} is not installed")
        }
        PullRequestTrouble::SignedOut { host } => {
            format!("not signed in to {host}, run gh auth login --hostname {host}")
        }
        PullRequestTrouble::Paused {
            host, resets_at, ..
        } => {
            let minutes = (resets_at - now).max(0).unsigned_abs().div_ceil(60);
            format!("{host} API limit nearly used up, resets in {minutes}m")
        }
        PullRequestTrouble::NotFound { message } | PullRequestTrouble::Failed { message } => {
            message.clone()
        }
        PullRequestTrouble::NoForge { host } => format!("no forge set up for {host}"),
        // `Unknown`, or a trouble a newer daemon sends.
        _ => "the daemon did not say why".to_owned(),
    }
}

/// `set` with nothing but what it says of pull request `id`.
pub(super) fn only(set: &SessionPullRequests, id: &PullRequestId) -> SessionPullRequests {
    let is_it = |branch: &BranchPullRequest| found(branch).is_some_and(|pr| pr.id == *id);
    let mut only = set.clone();
    only.branch = only.branch.filter(is_it);
    only.linked.retain(|link| link.id == *id);
    only.repos.retain(|repo| is_it(&repo.branch));
    only
}
