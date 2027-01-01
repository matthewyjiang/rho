//! A pull request as GitHub's GraphQL answers it, read in summary
//! ([`GhSummary`]) or in full ([`GhDetail`]), and as the service's model.

use serde::Deserialize;

use super::unix_seconds;
use crate::{
    gh::GH_ACTIONS,
    model::{
        ChangeKey, CheckRun, CheckStatus, CustomOffers, MergeMethod, Mergeable, Post, PrDetail,
        PrId, PrState, PrSummary, RepoId, Review, Rollup, Thread, ThreadSide, ThreadState, Verdict,
    },
};

/// A PR as a summary reads it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GhSummary {
    number: u32,
    title: String,
    url: String,
    pub(super) state: String,
    is_draft: bool,
    #[serde(default)]
    pub(super) is_cross_repository: bool,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    merged_at: Option<String>,
    updated_at: String,
    head_ref_oid: String,
    mergeable: String,
    review_decision: Option<String>,
    commits: Nodes<CommitNode>,
}

#[derive(Deserialize)]
struct Nodes<T> {
    #[serde(deserialize_with = "nodes", bound(deserialize = "T: Deserialize<'de>"))]
    nodes: Vec<Option<T>>,
}

/// GitHub can return null for the list or any entry. Keep the slots until
/// each check has been paired with its gate at the same index.
fn nodes<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Option<T>>, D::Error> {
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Deserialize)]
struct CommitNode {
    commit: Commit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    status_check_rollup: Option<GhRollup>,
    /// Asked by a full read only.
    #[serde(default)]
    check_suites: Option<Connection<GhSuite>>,
}

/// A check suite of the head commit: one app's checks on it, such as one
/// GitHub Actions workflow run's jobs.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhSuite {
    id: String,
    status: String,
    /// Set for a GitHub Actions workflow run's suite only.
    workflow_run: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct GhRollup {
    state: String,
    #[serde(default)]
    contexts: Option<Connection<GhCheck>>,
}

/// A check: a CI job, or a status another service set on the commit.
#[derive(Deserialize)]
#[serde(tag = "__typename", rename_all_fields = "camelCase")]
enum GhCheck {
    CheckRun {
        name: String,
        status: String,
        conclusion: Option<String>,
        details_url: Option<String>,
        check_suite: Option<CheckSuite>,
    },
    StatusContext {
        context: String,
        state: String,
        target_url: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckSuite {
    id: String,
    workflow_run: Option<WorkflowRun>,
}

#[derive(Deserialize)]
struct WorkflowRun {
    workflow: Workflow,
}

#[derive(Deserialize)]
struct Workflow {
    name: String,
}

/// The `gate` alias's head commit: whether each check is required.
#[derive(Deserialize)]
struct GateNode {
    commit: GateCommit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GateCommit {
    status_check_rollup: Option<GateRollup>,
}

#[derive(Deserialize)]
struct GateRollup {
    /// `null` where GitHub couldn't say.
    contexts: Nodes<GhGate>,
}

/// Whether one check is required, named so it can be matched to its check.
#[derive(Deserialize)]
#[serde(tag = "__typename", rename_all_fields = "camelCase")]
enum GhGate {
    CheckRun { name: String, is_required: bool },
    StatusContext { context: String, is_required: bool },
}

impl GhGate {
    /// Whether the check named `check` is required, if this is its gate.
    fn required_for(self, check: &str) -> Option<bool> {
        match self {
            GhGate::CheckRun { name, is_required }
            | GhGate::StatusContext {
                context: name,
                is_required,
            } => (name == check).then_some(is_required),
        }
    }
}

/// A PR as a full read takes it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GhDetail {
    #[serde(flatten)]
    summary: GhSummary,
    body: String,
    author: Option<Login>,
    head_ref_name: String,
    base_ref_name: String,
    additions: u32,
    deletions: u32,
    changed_files: u32,
    repository: GhMergeSettings,
    #[serde(default)]
    merged_by: Option<Login>,
    #[serde(default)]
    merge_commit: Option<Oid>,
    comments: Connection<GhComment>,
    reviews: Option<Connection<GhReview>>,
    review_threads: Connection<GhThread>,
    #[serde(default)]
    gate: Option<Nodes<GateNode>>,
}

/// How a PR's repository lets PRs merge.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhMergeSettings {
    merge_commit_allowed: bool,
    squash_merge_allowed: bool,
    rebase_merge_allowed: bool,
    viewer_default_merge_method: Option<String>,
}

impl GhMergeSettings {
    /// The methods allowed, the viewer's default first, else in GitHub's
    /// order.
    fn methods(&self) -> Vec<MergeMethod> {
        let default = match self.viewer_default_merge_method.as_deref() {
            Some("SQUASH") => Some(MergeMethod::Squash),
            Some("REBASE") => Some(MergeMethod::Rebase),
            Some("MERGE") => Some(MergeMethod::Merge),
            _ => None,
        };
        let mut methods: Vec<MergeMethod> = [
            (MergeMethod::Merge, self.merge_commit_allowed),
            (MergeMethod::Squash, self.squash_merge_allowed),
            (MergeMethod::Rebase, self.rebase_merge_allowed),
        ]
        .into_iter()
        .filter_map(|(method, allowed)| allowed.then_some(method))
        .collect();
        // Stable: the default first, the rest in GitHub's order.
        methods.sort_by_key(|method| Some(*method) != default);
        methods
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Login {
    login: String,
    /// Asked for posts' authors only.
    #[serde(default)]
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct Oid {
    oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection<T> {
    total_count: u32,
    #[serde(deserialize_with = "nodes", bound(deserialize = "T: Deserialize<'de>"))]
    nodes: Vec<Option<T>>,
}

impl<T> Connection<T> {
    /// Missing entries and those beyond the page are both unread.
    fn unread(&self) -> u32 {
        let read = u32::try_from(self.nodes.iter().flatten().count()).unwrap_or(u32::MAX);
        self.total_count.saturating_sub(read)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhComment {
    #[serde(default)]
    id: String,
    author: Option<Login>,
    #[serde(default)]
    author_association: Option<String>,
    body: String,
    created_at: String,
    /// When it was made public, which for a comment of a review written
    /// over time is when the review was sent; `None` for a draft, or when
    /// the read didn't ask.
    #[serde(default)]
    published_at: Option<String>,
    /// For a comment on a line: `PENDING` until its review is sent, when
    /// only its author can see it.
    #[serde(default)]
    state: Option<String>,
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhReview {
    #[serde(default)]
    id: String,
    author: Option<Login>,
    #[serde(default)]
    author_association: Option<String>,
    body: String,
    state: String,
    submitted_at: Option<String>,
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GhThread {
    id: String,
    is_resolved: bool,
    is_outdated: bool,
    path: String,
    line: Option<u32>,
    /// `LEFT` for the old version of the file, `RIGHT` for the new one.
    #[serde(default)]
    diff_side: Option<String>,
    /// `LINE` or `FILE`. One on a whole file still has a line, 1.
    #[serde(default)]
    subject_type: Option<String>,
    comments: Connection<GhComment>,
    /// Its newest comments, which `comments` may not reach.
    #[serde(default)]
    latest: Option<Nodes<GhComment>>,
}

/// Whose it is, and their picture: a deleted account's reads as GitHub
/// shows it, `ghost`, with none.
fn login(author: Option<Login>) -> (String, Option<String>) {
    author.map_or_else(
        || ("ghost".to_owned(), None),
        |author| (author.login, author.avatar_url),
    )
}

impl GhComment {
    fn into_post(self) -> Post {
        let (author, avatar_url) = login(self.author);
        Post {
            id: self.id,
            author,
            author_association: self.author_association,
            avatar_url,
            at: unix_seconds(self.published_at.as_deref().unwrap_or(&self.created_at))
                .unwrap_or_default(),
            body: self.body,
            verdict: None,
            url: self.url,
            restricted: self.state.as_deref() == Some("PENDING"),
        }
    }
}

impl GhReview {
    /// The review as a post, unless it says nothing: a review that only
    /// holds comments on lines, which their threads show, or one still
    /// being written.
    fn into_post(self) -> Option<Post> {
        let verdict = match self.state.as_str() {
            "APPROVED" => Verdict::Approved,
            "CHANGES_REQUESTED" => Verdict::ChangesRequested,
            "DISMISSED" => Verdict::Dismissed,
            "COMMENTED" if !self.body.trim().is_empty() => Verdict::Commented,
            _ => return None,
        };
        let (author, avatar_url) = login(self.author);
        Some(Post {
            id: self.id,
            author,
            author_association: self.author_association,
            avatar_url,
            at: unix_seconds(self.submitted_at.as_deref()?).unwrap_or_default(),
            body: self.body,
            verdict: Some(verdict),
            url: self.url,
            restricted: false,
        })
    }
}

/// The newest comments and reviews, oldest first, and how many older ones
/// weren't read. Of two lists cut short, each at its newest, the posts
/// older than the newer cut go too: the other list's posts from then
/// weren't read, and the timeline would have a hole.
fn timeline(comments: Connection<GhComment>, reviews: Connection<GhReview>) -> (Vec<Post>, u32) {
    let mut older = comments.unread() + reviews.unread();
    let oldest = |posts: &[Post], unread: u32| {
        (unread > 0)
            .then(|| posts.iter().map(|post| post.at).min())
            .flatten()
    };
    let comments_unread = comments.unread();
    let reviews_unread = reviews.unread();
    let comments: Vec<Post> = comments
        .nodes
        .into_iter()
        .flatten()
        .map(GhComment::into_post)
        .collect();
    let reviews: Vec<Post> = reviews
        .nodes
        .into_iter()
        .flatten()
        .filter_map(GhReview::into_post)
        .collect();
    let cut = oldest(&comments, comments_unread).max(oldest(&reviews, reviews_unread));
    let mut posts: Vec<Post> = comments.into_iter().chain(reviews).collect();
    if let Some(cut) = cut {
        let before = posts.len();
        posts.retain(|post| post.at >= cut);
        older += u32::try_from(before - posts.len()).unwrap_or(u32::MAX);
    }
    posts.sort_by_key(|post| post.at);
    (posts, older)
}

impl GhThread {
    /// The thread with its first comments and its newest, each once.
    pub(super) fn into_thread(self) -> Thread {
        let total = self.comments.total_count;
        let mut comments: Vec<Post> = self
            .comments
            .nodes
            .into_iter()
            .flatten()
            .map(GhComment::into_post)
            .collect();
        let latest = self
            .latest
            .into_iter()
            .flat_map(|latest| latest.nodes)
            .flatten();
        for post in latest.map(GhComment::into_post) {
            if !comments.iter().any(|read| read.url == post.url) {
                comments.push(post);
            }
        }
        comments.sort_by_key(|post| post.at);
        let read = u32::try_from(comments.len()).unwrap_or(u32::MAX);
        let line = match self.subject_type.as_deref() {
            Some("FILE") => None,
            _ => self.line,
        };
        Thread {
            id: self.id,
            path: self.path,
            line,
            side: match self.diff_side.as_deref() {
                Some("LEFT") => Some(ThreadSide::Old),
                Some("RIGHT") => Some(ThreadSide::New),
                _ => None,
            },
            state: match (self.is_resolved, self.is_outdated) {
                (true, _) => ThreadState::Resolved,
                (false, true) => ThreadState::Outdated,
                (false, false) => ThreadState::Open,
            },
            comments,
            more_comments: total.saturating_sub(read),
        }
    }
}

impl GhSummary {
    fn rollup(&self) -> Option<&GhRollup> {
        self.commits
            .nodes
            .last()?
            .as_ref()?
            .commit
            .status_check_rollup
            .as_ref()
    }

    pub(super) fn into_summary(self, repo: &RepoId) -> PrSummary {
        let rollup = match self.rollup().map(|rollup| rollup.state.as_str()) {
            None => Rollup::None,
            Some("SUCCESS") => Rollup::Passing,
            Some("FAILURE" | "ERROR") => Rollup::Failing,
            Some(_) => Rollup::Pending,
        };
        let state = match (self.state.as_str(), self.is_draft) {
            ("MERGED", _) => PrState::Merged,
            ("CLOSED", _) => PrState::Closed,
            (_, true) => PrState::Draft,
            _ => PrState::Open,
        };
        let mergeable = match self.mergeable.as_str() {
            "MERGEABLE" => Mergeable::Yes,
            "CONFLICTING" => Mergeable::Conflicting,
            // GitHub also answers `UNKNOWN` for each one merged or closed.
            _ => Mergeable::Unknown,
        };
        let review = match self.review_decision.as_deref() {
            Some("APPROVED") => Review::Approved,
            Some("CHANGES_REQUESTED") => Review::ChangesRequested,
            Some("REVIEW_REQUIRED") => Review::Required,
            _ => Review::None,
        };
        PrSummary {
            id: PrId {
                repo: repo.clone(),
                number: self.number,
            },
            title: self.title,
            url: self.url,
            state,
            change: ChangeKey {
                updated_at: self.updated_at,
                head_oid: self.head_ref_oid,
                repos: Vec::new(),
                rollup,
            },
            opened_at: self.created_at.as_deref().and_then(unix_seconds),
            merged_at: self.merged_at.as_deref().and_then(unix_seconds),
            mergeable: Some(mergeable),
            review: Some(review),
        }
    }
}

impl GhDetail {
    /// The detail as `viewer` read it.
    pub(super) fn into_detail(mut self, repo: &RepoId, viewer: Option<&str>) -> PrDetail {
        let commit = self
            .summary
            .commits
            .nodes
            .last_mut()
            .and_then(Option::as_mut)
            .map(|node| &mut node.commit);
        let (contexts, suites) = commit.map_or((None, None), |commit| {
            let contexts = commit
                .status_check_rollup
                .as_mut()
                .and_then(|rollup| rollup.contexts.take());
            (contexts, commit.check_suites.take())
        });
        let (queued_workflows, unread_suites) = suites.map_or((0, 0), |suites| {
            let checks = contexts
                .as_ref()
                .map_or(&[][..], |contexts| &contexts.nodes);
            (queued_workflows(&suites, checks), suites.unread())
        });
        let mut gates = self
            .gate
            .take()
            .and_then(|gate| gate.nodes.into_iter().next_back().flatten())
            .and_then(|node| node.commit.status_check_rollup)
            .map(|rollup| rollup.contexts.nodes)
            .unwrap_or_default()
            .into_iter();
        let (mut checks, checks_total) = match contexts {
            Some(contexts) => (
                contexts
                    .nodes
                    .into_iter()
                    .filter_map(|check| {
                        let gate = gates.next().flatten();
                        let mut check = check?.into_check();
                        check.required = gate.and_then(|gate| gate.required_for(&check.name));
                        Some(check)
                    })
                    .collect(),
                contexts.total_count,
            ),
            None => (Vec::new(), 0),
        };
        checks.sort_by_key(|check: &CheckRun| check.status);
        let reviews = self.reviews.unwrap_or(Connection {
            total_count: 0,
            nodes: Vec::new(),
        });
        let (posts, older_posts) = timeline(self.comments, reviews);
        let older_threads = self.review_threads.unread();
        PrDetail {
            posts,
            older_posts,
            threads: self
                .review_threads
                .nodes
                .into_iter()
                .flatten()
                .map(GhThread::into_thread)
                .collect(),
            older_threads,
            summary: self.summary.into_summary(repo),
            author: self.author.map(|author| author.login).unwrap_or_default(),
            head: self.head_ref_name,
            base: self.base_ref_name,
            body: self.body,
            additions: Some(self.additions),
            deletions: Some(self.deletions),
            changed_files: Some(self.changed_files),
            checks,
            checks_total,
            queued_workflows,
            unread_suites,
            merge_methods: self.repository.methods(),
            viewer: viewer.map_or(super::super::model::Viewer::Unspecified, |name| {
                super::super::model::Viewer::Login(name.to_owned())
            }),
            merged_by: self.merged_by.map(|author| author.login),
            merge_commit: self.merge_commit.map(|commit| commit.oid),
            actions: GH_ACTIONS.to_vec(),
            custom: CustomOffers::default(),
        }
    }
}

/// How many of the head commit's GitHub Actions workflow runs are still
/// going with none of their jobs listed as queued or running: queued before
/// their first job, or between one job and those that need it. GitHub lists
/// a job as a check only once it is made, so each such run has checks still
/// to come that `checks` can't show. Another app's suite doesn't count:
/// GitHub makes one for every installed app that listens for checks, and
/// one whose app never reports stays `QUEUED` with no checks for good.
fn queued_workflows(suites: &Connection<GhSuite>, checks: &[Option<GhCheck>]) -> u32 {
    let busy: Vec<&str> = checks
        .iter()
        .flatten()
        .filter_map(|check| match check {
            GhCheck::CheckRun {
                status,
                check_suite: Some(CheckSuite { id, .. }),
                ..
            } if status != "COMPLETED" => Some(id.as_str()),
            GhCheck::CheckRun { .. } | GhCheck::StatusContext { .. } => None,
        })
        .collect();
    let queued = suites
        .nodes
        .iter()
        .flatten()
        .filter(|suite| {
            suite.workflow_run.is_some()
                && suite.status != "COMPLETED"
                && !busy.contains(&suite.id.as_str())
        })
        .count();
    u32::try_from(queued).unwrap_or(u32::MAX)
}

impl GhCheck {
    /// The check, not yet knowing whether it is required.
    fn into_check(self) -> CheckRun {
        match self {
            GhCheck::CheckRun {
                name,
                status,
                conclusion,
                details_url,
                check_suite,
            } => {
                let status = match (status.as_str(), conclusion.as_deref()) {
                    ("COMPLETED", Some("SUCCESS")) => CheckStatus::Passed,
                    ("COMPLETED", Some("CANCELLED")) => CheckStatus::Cancelled,
                    ("COMPLETED", Some("SKIPPED")) => CheckStatus::Skipped,
                    ("COMPLETED", Some("NEUTRAL" | "STALE")) => CheckStatus::Neutral,
                    ("COMPLETED", _) => CheckStatus::Failed,
                    ("IN_PROGRESS", _) => CheckStatus::Running,
                    _ => CheckStatus::Pending,
                };
                let workflow = check_suite
                    .and_then(|suite| suite.workflow_run)
                    .map(|run| run.workflow.name);
                CheckRun {
                    name,
                    workflow,
                    status,
                    url: details_url,
                    required: None,
                }
            }
            GhCheck::StatusContext {
                context,
                state,
                target_url,
            } => CheckRun {
                name: context,
                workflow: None,
                status: match state.as_str() {
                    "SUCCESS" => CheckStatus::Passed,
                    "FAILURE" | "ERROR" => CheckStatus::Failed,
                    _ => CheckStatus::Pending,
                },
                url: target_url,
                required: None,
            },
        }
    }
}

#[cfg(test)]
#[path = "pull_tests.rs"]
mod tests;
