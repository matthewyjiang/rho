//! An adapter's answers as the pull request service's model, and the rules
//! of the format that no type holds. An error says what is wrong with the
//! answer, for the person who wrote the adapter.

use std::collections::HashSet;

use rho_protocol::{
    forge_adapter::{self as format, ActionKind, Description, Lookup, OptionalVerb, OrLater},
    methods::{LeftOutFile, LeftOutWhy, PullRequestActionKind},
};

use super::{custom, links::Links};
use crate::app::pull_requests::{
    model::{
        ChangeKey, CheckRun, CheckStatus, MergeMethod, Mergeable, Post, PrDetail, PrId, PrState,
        PrSummary, RepoHead, RepoId, Review, Rollup, Thread, ThreadSide, ThreadState, Verdict,
    },
    patch::{Changes, Cutter, FILE_START},
};

/// The login rho shows for a deleted account, as GitHub does.
const NO_ACCOUNT: &str = "ghost";

/// What rho calls the one check that stands for all of a pull request's,
/// when an adapter says how they stand and lists none.
const ALL_CHECKS: &str = "all checks";

/// What an adapter can do, of what this rho knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offers {
    /// The forge's name.
    pub(crate) name: String,
    pub(crate) detail: bool,
    pub(crate) diff: bool,
    pub(crate) status: bool,
    /// Whether its `branch` finds a pull request by commit too
    /// ([`Lookup::Commit`]): it gets `head_oid`, and is asked for a
    /// checkout with no branch of its own to look up.
    pub(crate) by_commit: bool,
    /// Without `merge` when there is no `detail`, which says how a
    /// repository lets one merge.
    pub(crate) actions: Vec<PullRequestActionKind>,
    /// Its custom actions, each id once. `actions` holds `custom` when
    /// there are any.
    pub(crate) custom: Vec<format::CustomAction>,
    /// The groups of `custom`, each id once.
    pub(crate) groups: Vec<format::CustomGroup>,
    /// The references `resolve` is asked about: none without that verb.
    pub(crate) links: Links,
}

impl TryFrom<Description> for Offers {
    /// Why its `reference_pattern` is wrong.
    type Error = String;

    fn try_from(description: Description) -> Result<Self, String> {
        let has = |verb| description.verbs.contains(&OrLater::Known(verb));
        let detail = has(OptionalVerb::Detail);
        let kinds = [
            (ActionKind::Comment, PullRequestActionKind::Comment),
            (ActionKind::Ready, PullRequestActionKind::Ready),
            (ActionKind::Draft, PullRequestActionKind::Draft),
            (ActionKind::Merge, PullRequestActionKind::Merge),
        ];
        let mut actions: Vec<_> = kinds
            .into_iter()
            .filter(|(kind, _)| description.actions.contains(&OrLater::Known(*kind)))
            .filter(|(kind, _)| detail || *kind != ActionKind::Merge)
            .map(|(_, action)| action)
            .collect();
        let mut custom = description.custom_actions;
        let mut seen = HashSet::new();
        custom.retain(|action| seen.insert(action.id.clone()));
        if !custom.is_empty() {
            actions.push(PullRequestActionKind::Custom);
        }
        let mut groups = description.groups;
        let mut seen = HashSet::new();
        groups.retain(|group| seen.insert(group.id.clone()));
        let links = Links::read(
            description.link_hosts,
            description.reference_pattern.as_deref(),
        )?;
        Ok(Self {
            detail,
            diff: has(OptionalVerb::Diff),
            status: has(OptionalVerb::Status),
            by_commit: description.lookup == Lookup::Commit,
            actions,
            custom,
            groups,
            links: if has(OptionalVerb::Resolve) {
                links
            } else {
                Links::default()
            },
            name: description.name,
        })
    }
}

impl Offers {
    pub(crate) fn merges(&self) -> bool {
        self.actions.contains(&PullRequestActionKind::Merge)
    }

    /// Whether it can merge a pull request in `state`.
    pub(crate) fn merges_in(&self, state: PrState) -> bool {
        self.merges() && state.is_open()
    }

    /// Whether the head of a pull request in `state` must be known: to
    /// merge it, or to do a pinned custom action offered for it.
    fn pins(&self, state: PrState) -> bool {
        let mut pinned = self.custom.iter().filter(|action| action.pinned);
        self.merges_in(state) || pinned.any(|action| custom::allows(action, state))
    }

    /// The custom action `id`, if it offers one.
    pub(crate) fn custom(&self, id: &str) -> Option<&format::CustomAction> {
        self.custom.iter().find(|action| action.id.as_str() == id)
    }
}

/// Which pull request an answer must be about.
#[derive(Clone, Copy)]
pub(crate) enum About<'a> {
    /// The one asked for.
    This(&'a PrId),
    /// Any on this host, as the one a branch has.
    AnyOn(&'a str),
}

/// What `answer` says a pull request changes, its patch cut to `limit`
/// bytes.
pub(crate) fn diff(answer: format::Diff, limit: u64) -> Result<Changes, String> {
    let patch = answer.patch.as_bytes();
    if !patch.is_empty() && !patch.starts_with(FILE_START) {
        return Err("`patch`: must start with `diff --git `, as git's patches do".to_owned());
    }
    let mut cutter = Cutter::new(limit);
    cutter.push(patch);
    // A shell's `$(...)` takes the last newline off, and git wants it.
    if !patch.is_empty() && !patch.ends_with(b"\n") {
        cutter.push(b"\n");
    }
    for file in answer.left_out {
        let why = match file.why {
            format::LeftOutWhy::NoText => LeftOutWhy::NoText,
            format::LeftOutWhy::Limit => LeftOutWhy::Limit,
            _ => LeftOutWhy::Unknown,
        };
        let (additions, deletions) = (file.additions.into(), file.deletions.into());
        cutter.leave_out(LeftOutFile::new(file.path, additions, deletions, why));
    }
    let cut = cutter.end();
    let files = u64::from(answer.files);
    if files < cut.seen {
        return Err(format!(
            "`files`: is {files}, and `patch` and `left_out` have {}",
            cut.seen
        ));
    }
    Ok(Changes {
        head_oid: answer.head_oid.into(),
        files,
        cut,
    })
}

pub(crate) fn summary(
    about: About<'_>,
    answer: format::Summary,
    offers: &Offers,
) -> Result<PrSummary, String> {
    let host = match about {
        About::This(pr) => pr.repo.host.as_str(),
        About::AnyOn(host) => host,
    };
    let id = PrId {
        repo: RepoId {
            host: host.to_owned(),
            owner: answer.repo.owner,
            name: answer.repo.name,
        },
        number: answer.number,
    };
    if let About::This(pr) = about {
        if id != *pr {
            return Err(format!("it is about {id}, and rho asked for {pr}"));
        }
    }
    let state = match answer.state {
        format::PullRequestState::Open => PrState::Open,
        format::PullRequestState::Draft => PrState::Draft,
        format::PullRequestState::Merged => PrState::Merged,
        format::PullRequestState::Closed => PrState::Closed,
        _ => return Err("`state`: rho doesn't know that state".to_owned()),
    };
    let pins = offers.pins(state);
    let unpinned = |field: &str| {
        format!(
            "`{field}`: missing, and the adapter can merge a pull request that is {}, or offers a pinned action for it",
            state.word()
        )
    };
    if pins && answer.head_oid.is_none() {
        return Err(unpinned("head_oid"));
    }
    let mut listed = HashSet::new();
    for (at, format::RepoHead { repo, head_oid, .. }) in answer.repos.iter().enumerate() {
        if !listed.insert((&repo.owner, &repo.name)) {
            return Err(format!(
                "`repos[{at}]`: {}/{} is listed twice",
                repo.owner, repo.name
            ));
        }
        if pins && head_oid.is_none() {
            return Err(unpinned(&format!("repos[{at}].head_oid")));
        }
    }
    let repos = answer
        .repos
        .into_iter()
        .map(|format::RepoHead { repo, head_oid, .. }| RepoHead {
            owner: repo.owner,
            name: repo.name,
            head_oid: head_oid.map(String::from).unwrap_or_default(),
        })
        .collect();
    Ok(PrSummary {
        id,
        title: answer.title,
        url: answer.url.into(),
        state,
        change: ChangeKey {
            updated_at: answer.updated_at.map(String::from).unwrap_or_default(),
            head_oid: answer.head_oid.map(String::from).unwrap_or_default(),
            repos,
            rollup: rollup(answer.rollup),
        },
        opened_at: answer.opened_at.map(|at| at.unix_seconds()),
        merged_at: answer.merged_at.map(|at| at.unix_seconds()),
        mergeable: answer.mergeable.map(mergeable),
        review: answer.review.and_then(review),
    })
}

/// The pull request on `host` that `resolve` named.
pub(crate) fn resolved(host: &str, answer: format::Resolved) -> Result<PrId, String> {
    let format::Resolved { repo, number, .. } = answer;
    if repo.owner.is_empty() || repo.name.is_empty() || number == 0 {
        return Err("it names no repository and number of a pull request".to_owned());
    }
    Ok(PrId {
        repo: RepoId {
            host: host.to_owned(),
            owner: repo.owner,
            name: repo.name,
        },
        number,
    })
}

fn rollup(rollup: Option<format::Rollup>) -> Rollup {
    match rollup {
        Some(format::Rollup::None) => Rollup::None,
        Some(format::Rollup::Pending) => Rollup::Pending,
        Some(format::Rollup::Passing) => Rollup::Passing,
        Some(format::Rollup::Failing) => Rollup::Failing,
        None | Some(_) => Rollup::Unsaid,
    }
}

fn mergeable(mergeable: format::Mergeable) -> Mergeable {
    match mergeable {
        format::Mergeable::Clean => Mergeable::Yes,
        format::Mergeable::Conflicting => Mergeable::Conflicting,
        _ => Mergeable::Unknown,
    }
}

fn review(review: format::Review) -> Option<Review> {
    match review {
        format::Review::None => Some(Review::None),
        format::Review::Required => Some(Review::Required),
        format::Review::ChangesRequested => Some(Review::ChangesRequested),
        format::Review::Approved => Some(Review::Approved),
        _ => None,
    }
}

/// The detail of the pull request `summary` is about, for an adapter that
/// has no `detail`.
pub(crate) fn detail_of(summary: PrSummary, offers: &Offers) -> PrDetail {
    let checks = Checks::new(Vec::new(), None, &summary);
    let custom = custom::offered(offers, summary.state, &[], Vec::new());
    PrDetail {
        custom,
        summary,
        author: String::new(),
        head: String::new(),
        base: String::new(),
        body: String::new(),
        additions: None,
        deletions: None,
        changed_files: None,
        checks: checks.listed,
        checks_total: checks.total,
        queued_workflows: checks.to_come,
        unread_suites: 0,
        posts: Vec::new(),
        older_posts: 0,
        threads: Vec::new(),
        older_threads: 0,
        merge_methods: Vec::new(),
        viewer: super::super::model::Viewer::Unspecified,
        merged_by: None,
        merge_commit: None,
        actions: offers.actions.clone(),
    }
}

pub(crate) fn detail(
    pr: &PrId,
    answer: format::Detail,
    offers: &Offers,
) -> Result<PrDetail, String> {
    let summary = summary(About::This(pr), answer.summary, offers)?;
    let custom = custom::offered(
        offers,
        summary.state,
        &answer.custom_actions,
        answer.scheduled,
    );
    let checks = answer.checks.into_iter().map(check).collect();
    let checks = Checks::new(checks, answer.checks_total, &summary);
    let page = summary.url.clone();
    let post = |answer| post(answer, &page);
    Ok(PrDetail {
        custom,
        author: answer.author.unwrap_or_default(),
        head: answer.head.unwrap_or_default(),
        base: answer.base.unwrap_or_default(),
        body: answer.body,
        additions: answer.additions,
        deletions: answer.deletions,
        changed_files: answer.changed_files,
        checks: checks.listed,
        checks_total: checks.total,
        queued_workflows: checks.to_come,
        unread_suites: 0,
        posts: answer.posts.into_iter().map(post).collect(),
        older_posts: answer.older_posts,
        threads: answer
            .threads
            .into_iter()
            .map(|thread| Thread {
                id: thread.id,
                path: thread.path,
                line: thread.line,
                side: match thread.side {
                    Some(format::ThreadSide::Old) => Some(ThreadSide::Old),
                    Some(format::ThreadSide::New) => Some(ThreadSide::New),
                    _ => None,
                },
                state: match thread.state {
                    format::ThreadState::Outdated => ThreadState::Outdated,
                    format::ThreadState::Resolved => ThreadState::Resolved,
                    _ => ThreadState::Open,
                },
                comments: thread.comments.into_iter().map(post).collect(),
                more_comments: thread.more_comments,
            })
            .collect(),
        older_threads: answer.older_threads,
        merge_methods: answer
            .merge_methods
            .into_iter()
            .filter_map(|method| match method {
                OrLater::Known(format::MergeMethod::Merge) => Some(MergeMethod::Merge),
                OrLater::Known(format::MergeMethod::Squash) => Some(MergeMethod::Squash),
                OrLater::Known(format::MergeMethod::Rebase) => Some(MergeMethod::Rebase),
                OrLater::Known(_) | OrLater::Later(_) => None,
            })
            .collect(),
        viewer: answer.viewer.map_or(
            super::super::model::Viewer::Unspecified,
            super::super::model::Viewer::Login,
        ),
        merged_by: answer.merged_by,
        merge_commit: answer.merge_commit.map(String::from),
        actions: offers.actions.clone(),
        summary,
    })
}

/// A pull request's checks as the service judges them.
struct Checks {
    /// Those that need a look first.
    listed: Vec<CheckRun>,
    total: u32,
    /// Counted as [`PrDetail::queued_workflows`]: checks no list names yet.
    to_come: u32,
}

impl Checks {
    /// Makes `listed`, of `total` when the adapter says, agree with the
    /// rollup of `summary`: checks it says are pending or failing are never
    /// read as all passed, though the required ones listed may be. One check
    /// stands for them all when none is listed, and for the failed one when
    /// only the others are.
    fn new(mut listed: Vec<CheckRun>, total: Option<u32>, summary: &PrSummary) -> Self {
        let rollup = summary.change.rollup;
        let all = |status| CheckRun {
            name: ALL_CHECKS.to_owned(),
            workflow: None,
            status,
            url: Some(summary.url.clone()),
            required: None,
        };
        if listed.is_empty() {
            let status = match rollup {
                Rollup::None | Rollup::Unsaid => {
                    return Self {
                        listed,
                        total: total.unwrap_or_default(),
                        to_come: 0,
                    }
                }
                Rollup::Pending => CheckStatus::Pending,
                Rollup::Passing => CheckStatus::Passed,
                Rollup::Failing => CheckStatus::Failed,
            };
            return Self {
                listed: vec![all(status)],
                total: 1,
                to_come: 0,
            };
        }
        let failed =
            |check: &CheckRun| matches!(check.status, CheckStatus::Failed | CheckStatus::Cancelled);
        if rollup == Rollup::Failing && !listed.iter().any(failed) {
            listed.push(all(CheckStatus::Failed));
        }
        // What needs a look first, as the service lists them.
        listed.sort_by_key(|check| check.status);
        let running = listed
            .iter()
            .any(|check| matches!(check.status, CheckStatus::Running | CheckStatus::Pending));
        Self {
            total: total.unwrap_or_default().max(count(listed.len())),
            to_come: u32::from(rollup == Rollup::Pending && !running),
            listed,
        }
    }
}

fn count(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

fn check(answer: format::Check) -> CheckRun {
    CheckRun {
        name: answer.name,
        workflow: answer.workflow,
        status: match answer.status {
            format::CheckStatus::Failed => CheckStatus::Failed,
            format::CheckStatus::Running => CheckStatus::Running,
            format::CheckStatus::Cancelled => CheckStatus::Cancelled,
            format::CheckStatus::Passed => CheckStatus::Passed,
            format::CheckStatus::Neutral => CheckStatus::Neutral,
            format::CheckStatus::Skipped => CheckStatus::Skipped,
            _ => CheckStatus::Pending,
        },
        url: answer.url.map(String::from),
        required: answer.required,
    }
}

/// `answer`, showing at the pull request's `page` when it names no place of
/// its own.
fn post(answer: format::Post, page: &str) -> Post {
    Post {
        id: answer.id,
        author: answer.author.unwrap_or_else(|| NO_ACCOUNT.to_owned()),
        author_association: answer.author_association,
        avatar_url: answer.avatar_url.map(String::from),
        at: answer.at.unix_seconds(),
        body: answer.body,
        verdict: answer.verdict.map(|verdict| match verdict {
            format::Verdict::Approved => Verdict::Approved,
            format::Verdict::ChangesRequested => Verdict::ChangesRequested,
            format::Verdict::Dismissed => Verdict::Dismissed,
            _ => Verdict::Commented,
        }),
        url: answer.url.map_or_else(|| page.to_owned(), String::from),
        // The format has no word for it.
        restricted: false,
    }
}
