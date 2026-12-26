//! The PR service's types as `rho-protocol` sends them: one session's view
//! ([`session`]), and each pull request's summary and detail. The model
//! stays the service's own, so the wire, the records and the parser change
//! apart, as `daemon_host/wire.rs` keeps the host's types.

use rho_protocol as wire;
use rho_sdk::SessionId;

use super::{
    adapter::run::{AdapterFailed, FailedAs},
    checkout::Checkout,
    gh::ReadError,
    model::{
        Budget, ChangeKey, CheckRun, CheckStatus, Found, MergeMethod, Mergeable, Post, PrDetail,
        PrId, PrState, PrSummary, RepoId, Review, Rollup, Thread, ThreadSide, ThreadState, Verdict,
    },
    poller::BUDGET_FLOOR,
    record::{Link, LinkOrigin},
    service::{Detailed, State, Trouble},
};

/// `session`'s pull requests in `state`, as clients see them: its links in
/// the order linked, each with its newest summary, and its branch's, once
/// a client listed or showed it since the daemon started. `paused` names a
/// host's budget while reads of it wait; that wins over a read's own
/// trouble, since nothing is read there until it resets. A workspace in no
/// repository that holds some has each one's branch too.
pub(super) fn session(
    state: &State,
    paused: impl Fn(&str) -> Option<Budget>,
    session: &SessionId,
) -> wire::SessionPullRequests {
    let linked = state.sessions.get(session).map_or_else(Vec::new, |entry| {
        entry
            .record
            .links()
            .iter()
            .map(|link| linked(state, &paused, link))
            .collect()
    });
    let interest = state.interest.session(session);
    let checkout = interest.map(|interest| interest.checkout());
    let cut_short = interest.is_some_and(|interest| interest.cut_short());
    let own = checkout.map(|checkout| branch(state, &paused, checkout));
    let (repos, left_out) = match checkout {
        Some(Checkout::Repos { repos, left_out }) => {
            let repos = repos
                .iter()
                .filter_map(|repo| {
                    let folder = wire::HostPath::new(repo.folder.to_str()?);
                    let branch = branch(state, &paused, &repo.checkout);
                    Some(wire::RepoPullRequest::new(folder, branch))
                })
                .collect();
            let left_out = u32::try_from(*left_out).unwrap_or(u32::MAX);
            (repos, left_out)
        }
        Some(
            Checkout::NotGit
            | Checkout::Detached { .. }
            | Checkout::NoForge { .. }
            | Checkout::DefaultBranch { .. }
            | Checkout::Branch { .. },
        )
        | None => (Vec::new(), 0),
    };
    wire::SessionPullRequests::new(own, linked).with_repos(repos, left_out, cut_short)
}

/// `link` with the last read of its pull request.
fn linked(
    state: &State,
    paused: &impl Fn(&str) -> Option<Budget>,
    link: &Link,
) -> wire::LinkedPullRequest {
    let snapshot = state.snapshots.get(&link.pr);
    let host = link.pr.repo.host.as_str();
    let mut linked = wire::LinkedPullRequest::new(
        wire::PullRequestId::from(&link.pr),
        link.url.clone(),
        link.origin.into(),
        link.linked_at,
    );
    linked.watched = link.watch.is_some();
    linked.summary = snapshot
        .and_then(|snapshot| snapshot.summary.as_ref())
        .map(wire::PullRequestSummary::from);
    linked.trouble = trouble(
        host,
        paused(host),
        snapshot
            .and_then(|snapshot| snapshot.link_trouble(link))
            .as_ref(),
    );
    linked
}

/// What `checkout` is on, and what the last lookup of its branch found.
/// A branch never answered is still looking; a lookup that failed keeps
/// what the one before it found, and says why, as does a failed read of
/// the pull request it found. A detached head or default branch looked up
/// by commit says what it is on until a pull request is found. While a
/// lookup by commit finds none, the checkout shows the one it keeps
/// ([`State::kept`]).
fn branch(
    state: &State,
    paused: &impl Fn(&str) -> Option<Budget>,
    checkout: &Checkout,
) -> wire::BranchPullRequest {
    let (branch, unfound) = match checkout {
        // The repositories it holds answer for themselves.
        Checkout::NotGit | Checkout::Repos { .. } => {
            return wire::BranchPullRequest::new(None, wire::BranchLookup::NotGit, None)
        }
        Checkout::Detached { commit, lookup } => {
            let on = wire::BranchLookup::Detached {
                commit: commit.clone(),
            };
            match lookup {
                Some(lookup) => (&lookup.branch, Some(on)),
                None => return wire::BranchPullRequest::new(None, on, None),
            }
        }
        Checkout::NoForge { branch } => {
            let lookup = wire::BranchLookup::NoForge;
            return wire::BranchPullRequest::new(Some(branch.clone()), lookup, None);
        }
        Checkout::DefaultBranch { branch, lookup } => {
            let on = wire::BranchLookup::DefaultBranch;
            match lookup {
                Some(lookup) => (&lookup.branch, Some(on)),
                None => return wire::BranchPullRequest::new(Some(branch.clone()), on, None),
            }
        }
        Checkout::Branch { branch, .. } => (branch, None),
    };
    let name = branch.head.branch().map(str::to_owned);
    if state.is_default(branch) {
        return wire::BranchPullRequest::new(name, wire::BranchLookup::DefaultBranch, None);
    }
    let read = state.branches.get(branch);
    let found = read.and_then(|read| read.found.as_ref());
    let kept = match found {
        Some(Found::Pr(_)) => None,
        Some(Found::None | Found::OnlyForks(_)) | None => state
            .kept(checkout)
            .and_then(|kept| state.branches.get(kept)?.found.as_ref()),
    };
    let lookup = match kept.or(found) {
        None => wire::BranchLookup::Looking,
        Some(Found::None) => wire::BranchLookup::None,
        Some(Found::OnlyForks(forks)) => wire::BranchLookup::OnlyForks {
            count: u32::try_from(*forks).unwrap_or(u32::MAX),
        },
        Some(Found::Pr(found)) => {
            // A read of the PR since the lookup is newer; the lookup's own
            // summary went into its snapshot too.
            let newest = state
                .snapshots
                .get(&found.id)
                .and_then(|snapshot| snapshot.summary.as_ref())
                .unwrap_or(found);
            wire::BranchLookup::Found {
                pull_request: Box::new(newest.into()),
            }
        }
    };
    let lookup = match (lookup, unfound) {
        (found @ wire::BranchLookup::Found { .. }, _) | (found, None) => found,
        (_, Some(on)) => on,
    };
    let found_trouble = state
        .found_for(checkout)
        .and_then(|pr| state.snapshots.get(pr))
        .and_then(|snapshot| snapshot.trouble.as_ref());
    let own = read
        .and_then(|read| read.trouble.as_ref())
        .or(found_trouble);
    let host = branch.repo.host.as_str();
    wire::BranchPullRequest::new(name, lookup, trouble(host, paused(host), own))
}

/// Why what was last read of something on `host` may be out of date: its
/// budget while `paused`, else why its last read failed.
fn trouble(
    host: &str,
    paused: Option<Budget>,
    failed: Option<&Trouble>,
) -> Option<wire::PullRequestTrouble> {
    if let Some(budget) = paused {
        return Some(wire::PullRequestTrouble::Paused {
            host: host.to_owned(),
            remaining: budget.remaining,
            floor: BUDGET_FLOOR,
            resets_at: budget.resets_at,
        });
    }
    Some(match failed? {
        Trouble::Refused(why) => wire::PullRequestTrouble::NotFound {
            message: why.clone(),
        },
        Trouble::Failed(ReadError::NotInstalled(_)) => wire::PullRequestTrouble::NotInstalled,
        Trouble::Failed(ReadError::SignedOut(_)) => wire::PullRequestTrouble::SignedOut {
            host: host.to_owned(),
        },
        Trouble::Failed(ReadError::NoForge(_)) => wire::PullRequestTrouble::NoForge {
            host: host.to_owned(),
        },
        Trouble::Failed(ReadError::Adapter(AdapterFailed {
            kind: FailedAs::NotFound,
            message,
        })) => wire::PullRequestTrouble::NotFound {
            message: message.clone(),
        },
        Trouble::Failed(
            ReadError::Failed(message) | ReadError::Adapter(AdapterFailed { message, .. }),
        ) => wire::PullRequestTrouble::Failed {
            message: message.clone(),
        },
    })
}

impl From<&wire::PullRequestId> for PrId {
    fn from(id: &wire::PullRequestId) -> Self {
        Self {
            repo: RepoId {
                host: id.host.clone(),
                owner: id.owner.clone(),
                name: id.name.clone(),
            },
            number: id.number,
        }
    }
}

impl From<&PrId> for wire::PullRequestId {
    fn from(pr: &PrId) -> Self {
        Self::new(&pr.repo.host, &pr.repo.owner, &pr.repo.name, pr.number)
    }
}

impl From<&PrSummary> for wire::PullRequestSummary {
    fn from(summary: &PrSummary) -> Self {
        let PrSummary {
            id,
            title,
            url,
            state,
            change,
            opened_at: _,
            merged_at: _,
            mergeable,
            review,
        } = summary;
        let ChangeKey {
            updated_at,
            head_oid,
            repos,
            rollup,
        } = change;
        let mut sent = Self::new(
            id.into(),
            title,
            url,
            (*state).into(),
            (*rollup).into(),
            head_oid,
            updated_at,
        );
        if state.is_open() {
            sent.mergeable = mergeable.map(Into::into);
            sent.review = review.map(Into::into);
        }
        sent.repos = repos
            .iter()
            .map(|each| wire::PullRequestRepoHead::new(&each.owner, &each.name, &each.head_oid))
            .collect();
        sent.seen = change.seen();
        sent
    }
}

impl From<&Detailed> for wire::PullRequestDetail {
    /// Every field of the detail, named, so a new one is not forgotten.
    fn from(detailed: &Detailed) -> Self {
        let Detailed { detail, at } = detailed;
        let PrDetail {
            summary,
            author,
            head,
            base,
            body,
            additions,
            deletions,
            changed_files,
            checks,
            checks_total,
            // The protocol doesn't carry these yet: clients see only the
            // checks already made.
            queued_workflows: _,
            unread_suites: _,
            posts,
            older_posts,
            threads,
            older_threads,
            merge_methods,
            viewer,
            merged_by,
            merge_commit,
            actions,
            custom,
        } = detail;
        let mut sent = Self::new(summary.into(), at / 1000);
        sent.author.clone_from(author);
        sent.head.clone_from(head);
        sent.base.clone_from(base);
        sent.body.clone_from(body);
        let counts = [additions, deletions, changed_files];
        sent.counts_incomplete = counts.iter().any(|count| count.is_none());
        sent.additions = additions.unwrap_or_default();
        sent.deletions = deletions.unwrap_or_default();
        sent.changed_files = changed_files.unwrap_or_default();
        // An adapter that didn't say.
        let unsaid = wire::PullRequestReview::Unknown;
        sent.review = summary.review.map_or(unsaid, Into::into);
        sent.mergeable = detail.mergeable().into();
        sent.merge_methods = merge_methods.iter().map(|&method| method.into()).collect();
        sent.checks = checks.iter().map(Into::into).collect();
        sent.checks_total = *checks_total;
        sent.posts = posts.iter().map(Into::into).collect();
        sent.older_posts = *older_posts;
        sent.threads = threads.iter().map(Into::into).collect();
        sent.older_threads = *older_threads;
        sent.viewer = viewer.login().map(str::to_owned);
        sent.merged_by.clone_from(merged_by);
        sent.merge_commit.clone_from(merge_commit);
        sent.actions.clone_from(actions);
        sent.custom_actions.clone_from(&custom.actions);
        sent.custom_groups.clone_from(&custom.groups);
        sent.scheduled.clone_from(&custom.scheduled);
        sent
    }
}

impl From<&CheckRun> for wire::PullRequestCheck {
    fn from(check: &CheckRun) -> Self {
        let CheckRun {
            name,
            workflow,
            status,
            url,
            required,
        } = check;
        Self::new(
            name,
            workflow.clone(),
            (*status).into(),
            url.clone(),
            *required,
        )
    }
}

impl From<&Post> for wire::PullRequestPost {
    fn from(post: &Post) -> Self {
        let Post {
            id,
            author,
            author_association,
            avatar_url,
            at,
            body,
            verdict,
            url,
        } = post;
        let mut sent = Self::new(id, author, *at, body, url);
        sent.author_association.clone_from(author_association);
        sent.avatar_url.clone_from(avatar_url);
        sent.verdict = (*verdict).map(Into::into);
        sent
    }
}

impl From<&Thread> for wire::PullRequestThread {
    fn from(thread: &Thread) -> Self {
        let Thread {
            id,
            path,
            line,
            side,
            state,
            comments,
            more_comments,
        } = thread;
        Self::new(
            id,
            path,
            *line,
            (*state).into(),
            comments.iter().map(Into::into).collect(),
            *more_comments,
        )
        // It says how to count the line, so without one there is none.
        .with_side(line.and(*side).map(Into::into))
    }
}

impl From<LinkOrigin> for wire::PullRequestLinkOrigin {
    fn from(origin: LinkOrigin) -> Self {
        match origin {
            LinkOrigin::User => Self::User,
            LinkOrigin::Agent => Self::Agent,
            LinkOrigin::Branch => Self::Branch,
        }
    }
}

impl From<PrState> for wire::PullRequestState {
    fn from(state: PrState) -> Self {
        match state {
            PrState::Open => Self::Open,
            PrState::Draft => Self::Draft,
            PrState::Merged => Self::Merged,
            PrState::Closed => Self::Closed,
        }
    }
}

impl From<Rollup> for wire::PullRequestRollup {
    fn from(rollup: Rollup) -> Self {
        match rollup {
            Rollup::None => Self::None,
            Rollup::Pending => Self::Pending,
            Rollup::Passing => Self::Passing,
            Rollup::Failing => Self::Failing,
            Rollup::Unsaid => Self::Unknown,
        }
    }
}

impl From<Review> for wire::PullRequestReview {
    fn from(review: Review) -> Self {
        match review {
            Review::None => Self::None,
            Review::Required => Self::Required,
            Review::ChangesRequested => Self::ChangesRequested,
            Review::Approved => Self::Approved,
        }
    }
}

impl From<Mergeable> for wire::PullRequestMergeable {
    /// The model's `Unknown` is "not worked out yet"; the wire keeps
    /// `Unknown` for a value a newer daemon sends.
    fn from(mergeable: Mergeable) -> Self {
        match mergeable {
            Mergeable::Yes => Self::Clean,
            Mergeable::Conflicting => Self::Conflicting,
            Mergeable::Unknown => Self::Undetermined,
        }
    }
}

impl From<MergeMethod> for wire::PullRequestMergeMethod {
    fn from(method: MergeMethod) -> Self {
        match method {
            MergeMethod::Merge => Self::Merge,
            MergeMethod::Squash => Self::Squash,
            MergeMethod::Rebase => Self::Rebase,
        }
    }
}

impl From<CheckStatus> for wire::PullRequestCheckStatus {
    fn from(status: CheckStatus) -> Self {
        match status {
            CheckStatus::Failed => Self::Failed,
            CheckStatus::Running => Self::Running,
            CheckStatus::Pending => Self::Pending,
            CheckStatus::Cancelled => Self::Cancelled,
            CheckStatus::Passed => Self::Passed,
            CheckStatus::Neutral => Self::Neutral,
            CheckStatus::Skipped => Self::Skipped,
        }
    }
}

impl From<Verdict> for wire::PullRequestVerdict {
    fn from(verdict: Verdict) -> Self {
        match verdict {
            Verdict::Approved => Self::Approved,
            Verdict::ChangesRequested => Self::ChangesRequested,
            Verdict::Commented => Self::Commented,
            Verdict::Dismissed => Self::Dismissed,
        }
    }
}

impl From<ThreadSide> for wire::PullRequestThreadSide {
    fn from(side: ThreadSide) -> Self {
        match side {
            ThreadSide::Old => Self::Old,
            ThreadSide::New => Self::New,
        }
    }
}

impl From<ThreadState> for wire::PullRequestThreadState {
    fn from(state: ThreadState) -> Self {
        match state {
            ThreadState::Open => Self::Open,
            ThreadState::Outdated => Self::Outdated,
            ThreadState::Resolved => Self::Resolved,
        }
    }
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
