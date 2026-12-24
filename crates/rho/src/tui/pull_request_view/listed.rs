//! The pull requests of a session as `/pr` goes through them, and why there
//! is none or one could not be read.

use rho_protocol::{
    BranchLookup, LinkedPullRequest, PullRequestId, PullRequestSummary, PullRequestTrouble,
    SessionPullRequests,
};

/// One of a session's pull requests: its branch's, or one linked to it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Listed<'a> {
    pub(super) id: &'a PullRequestId,
    pub(super) url: &'a str,
    /// Absent before the daemon first read it.
    pub(super) summary: Option<&'a PullRequestSummary>,
    /// Absent for a branch's pull request that is not linked too.
    pub(super) link: Option<&'a LinkedPullRequest>,
    /// Why the summary may be out of date, or absent.
    pub(super) trouble: Option<&'a PullRequestTrouble>,
}

/// The branch's pull request, then the linked ones in the order linked, each
/// once.
pub(super) fn listed(set: &SessionPullRequests) -> Vec<Listed<'_>> {
    let branch = set.branch_pull_request().map(|summary| {
        let link = set.link(&summary.id);
        Listed {
            id: &summary.id,
            url: &summary.url,
            summary: Some(summary),
            link,
            trouble: link
                .and_then(|link| link.trouble.as_ref())
                .or_else(|| set.branch.as_ref()?.trouble.as_ref()),
        }
    });
    let of_branch = branch.map(|branch| branch.id);
    let linked = set.linked.iter().map(|link| Listed {
        id: &link.id,
        url: &link.url,
        summary: link.summary.as_ref(),
        link: Some(link),
        trouble: link.trouble.as_ref(),
    });
    branch
        .into_iter()
        .chain(linked.filter(|linked| Some(linked.id) != of_branch))
        .collect()
}

/// What to say in place of a pull request when `set` has none.
pub(super) fn none_text(set: &SessionPullRequests, now: i64) -> String {
    const LOADING: &str = "Loading";
    let Some(branch) = &set.branch else {
        return LOADING.to_owned();
    };
    if let Some(trouble) = &branch.trouble {
        return format!(
            "could not look for a pull request: {}",
            trouble_text(trouble, now)
        );
    }
    let name = branch.branch.as_deref().unwrap_or("this branch");
    match &branch.lookup {
        BranchLookup::Looking => LOADING.to_owned(),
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
        PullRequestTrouble::NotInstalled => "gh is not installed".to_owned(),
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
    let branch = set
        .branch_pull_request()
        .filter(|pr| pr.id == *id)
        .and(set.branch.clone());
    SessionPullRequests::new(branch, set.link(id).cloned().into_iter().collect())
}
