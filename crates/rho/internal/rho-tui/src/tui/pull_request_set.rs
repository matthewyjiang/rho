//! What a session's [`SessionPullRequests`] say, whether its folder is a
//! repository or holds several. Pure, for every view of them.

use rho_protocol::{
    BranchLookup, BranchPullRequest, HostPath, PullRequestId, PullRequestState, PullRequestSummary,
    SessionPullRequests,
};

fn is_not_git(set: &SessionPullRequests) -> bool {
    set.branch
        .as_ref()
        .is_some_and(|branch| branch.lookup == BranchLookup::NotGit)
}

/// What the folder and each repository it holds has checked out.
pub(super) fn branches(set: &SessionPullRequests) -> impl Iterator<Item = &BranchPullRequest> {
    let repos = set.repos.iter().map(|repo| &repo.branch);
    set.branch.iter().chain(repos)
}

/// The pull request its lookup found, if it found one.
pub(super) fn found(branch: &BranchPullRequest) -> Option<&PullRequestSummary> {
    match &branch.lookup {
        BranchLookup::Found { pull_request } => Some(pull_request),
        _ => None,
    }
}

/// The pull requests of the repositories the folder holds, by the folder of
/// each and most recently used first.
pub(super) fn found_in_repos(
    set: &SessionPullRequests,
) -> impl Iterator<Item = (&HostPath, &BranchPullRequest, &PullRequestSummary)> {
    set.repos
        .iter()
        .filter_map(|repo| Some((&repo.folder, &repo.branch, found(&repo.branch)?)))
}

/// The one to show for all the folder's repositories where there is room for
/// one: the first still open, else the first.
pub(super) fn one_of_repos(set: &SessionPullRequests) -> Option<(&HostPath, &PullRequestSummary)> {
    let all = || found_in_repos(set).map(|(folder, _, pr)| (folder, pr));
    all().find(|(_, pr)| is_open(pr)).or_else(|| all().next())
}

pub(super) fn is_open(pr: &PullRequestSummary) -> bool {
    matches!(pr.state, PullRequestState::Open | PullRequestState::Draft)
}

/// `#12`, after its repository's name where the folder is in none, so doesn't
/// say it.
pub(super) fn name_in(set: &SessionPullRequests, id: &PullRequestId) -> String {
    if is_not_git(set) {
        format!("{} #{}", id.name, id.number)
    } else {
        format!("#{}", id.number)
    }
}

/// Takes `now` for the pull request it is of, wherever `set` has it.
pub(super) fn take_summary(set: &mut SessionPullRequests, now: &PullRequestSummary) {
    let repos = set.repos.iter_mut().map(|repo| &mut repo.branch);
    for branch in set.branch.iter_mut().chain(repos) {
        if let BranchLookup::Found { pull_request } = &mut branch.lookup {
            if pull_request.id == now.id {
                pull_request.as_mut().clone_from(now);
            }
        }
    }
    for link in &mut set.linked {
        if link.id == now.id {
            link.summary = Some(now.clone());
        }
    }
}

/// How many branches of `set` are being looked up for the first time.
pub(super) fn still_looking(set: &SessionPullRequests) -> usize {
    branches(set)
        .filter(|branch| branch.lookup == BranchLookup::Looking && branch.trouble.is_none())
        .count()
}

/// Whether a branch of `set` is being looked up for the first time.
pub(super) fn is_looking(set: &SessionPullRequests) -> bool {
    still_looking(set) > 0
}

#[cfg(test)]
#[path = "pull_request_set_tests.rs"]
mod tests;
