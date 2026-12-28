//! What a pull request is, as rho reads it from a forge: the repositories,
//! branches and PRs it names, what a read finds, and what one batched query
//! asks and answers. Plain data, read by [`super::gh_query`] and consumed by
//! the PR service.

use rho_protocol::methods::{
    PullRequestActionKind, PullRequestCustomAction, PullRequestCustomGroup, PullRequestScheduled,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::gh::ReadError;

/// GitHub's host, which the built-in `gh` serves in every
/// [`super::registry::ForgeRegistry`].
pub(crate) const GITHUB: &str = "github.com";

/// A repository on a forge, named as its origin remote's URL names it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct RepoId {
    /// Such as `github.com`, in lowercase.
    pub(crate) host: String,
    pub(crate) owner: String,
    pub(crate) name: String,
}

impl RepoId {
    /// The repository a remote `url` names: `https://host/owner/name`,
    /// `ssh://git@host:22/owner/name.git`, or `git@host:owner/name.git`.
    /// `None` for a local path or a URL without an owner. A path of more
    /// than two segments is read as a proxy's prefix, then the repository.
    pub(crate) fn from_url(url: &str) -> Option<Self> {
        let location = crate::git::remote::location(url)?;
        let mut segments = location
            .path
            .rsplit('/')
            .filter(|segment| !segment.is_empty());
        let name = segments.next()?;
        let owner = segments.next()?;
        Some(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
            host: location.host,
        })
    }

    /// [`Self::from_url`] on a forge whose owners may hold `/`, as GitLab's
    /// subgroups do: the owner is all of the path before the name.
    pub(crate) fn from_url_nested(url: &str) -> Option<Self> {
        let location = crate::git::remote::location(url)?;
        Self::nested(location.host, &location.path)
    }

    pub(super) fn nested(host: String, path: &str) -> Option<Self> {
        let (owner, name) = path.rsplit_once('/')?;
        if owner.is_empty() || name.is_empty() {
            return None;
        }
        Some(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
            host,
        })
    }
}

/// What a workspace has checked out in a repository, which may have a pull
/// request: a branch, or a commit looked up instead.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BranchId {
    pub(crate) repo: RepoId,
    pub(crate) head: Head,
}

impl BranchId {
    /// Whether `other` is this, or its branch looked up by name alone, which
    /// this becomes once its host's adapter says it goes by branch.
    pub(crate) fn is_or_becomes(&self, other: &Self) -> bool {
        let by_name = match &other.head {
            Head::Branch(name) => self.head.branch() == Some(name),
            Head::Commit { .. } => false,
        };
        self.repo == other.repo && (by_name || self.head == other.head)
    }
}

/// What a lookup asks the forge by.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Head {
    /// A branch, for the pull request that merges from it.
    Branch(String),
    /// The commit HEAD is at, by its whole id, on `branch` or on none, for
    /// an adapter whose `describe` says its `branch` finds pull requests by
    /// commit too, or that hasn't described itself yet. Only an adapter that
    /// says so is asked by one.
    Commit { oid: String, branch: Option<String> },
}

impl Head {
    /// The branch checked out, if any.
    pub(crate) fn branch(&self) -> Option<&str> {
        match self {
            Self::Branch(branch) => Some(branch),
            Self::Commit { branch, .. } => branch.as_deref(),
        }
    }

    /// The commit looked up by, if any.
    pub(crate) fn oid(&self) -> Option<&str> {
        match self {
            Self::Branch(_) => None,
            Self::Commit { oid, .. } => Some(oid),
        }
    }
}

impl std::fmt::Display for Head {
    /// `fix/login`, `fix/login at 8f2c1d7b0e6a`, or `commit 8f2c1d7b0e6a` on
    /// no branch.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Branch(branch) => f.write_str(branch),
            Self::Commit { oid, branch } => {
                let short = oid.get(..12).unwrap_or(oid);
                match branch {
                    Some(branch) => write!(f, "{branch} at {short}"),
                    None => write!(f, "commit {short}"),
                }
            }
        }
    }
}

/// A pull request, by its repository and number.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct PrId {
    pub(crate) repo: RepoId,
    pub(crate) number: u32,
}

impl std::fmt::Display for PrId {
    /// `owner/name#12`, as GitHub names a PR.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}#{}", self.repo.owner, self.repo.name, self.number)
    }
}

impl PrId {
    /// Where the PR shows on a GitHub host: `https://host/owner/name/pull/12`.
    pub(crate) fn url(&self) -> String {
        let RepoId { host, owner, name } = &self.repo;
        format!("https://{host}/{owner}/{name}/pull/{}", self.number)
    }

    /// The GitHub PR `text` names: its URL (`https://github.com/owner/name/pull/12`),
    /// `owner/name#12`, or `#12` or `12` in `repo`, the workspace's origin.
    ///
    /// # Errors
    ///
    /// When `text` names no PR, or only a number with no `repo`: why.
    pub(crate) fn parse(text: &str, repo: Option<&RepoId>) -> Result<Self, &'static str> {
        const FORMS: &str = "Give the pull request's URL, owner/name#number, or #number.";
        const NOT_A_PR_URL: &str = "That URL is not a GitHub pull request's, such as \
                                    https://github.com/owner/name/pull/12. For another forge, \
                                    name an adapter under its host in [forges] in config.toml.";
        let text = text.trim();
        let number = |text: &str| text.parse::<u32>().ok().filter(|&number| number > 0);
        if let Some((_, rest)) = text.split_once("://") {
            let mut parts = rest.split('/');
            let (Some(host), Some(owner), Some(name), Some("pull"), Some(n)) = (
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
                parts.next(),
            ) else {
                return Err(NOT_A_PR_URL);
            };
            let number = number(n.split(['#', '?']).next().unwrap_or(n)).ok_or(NOT_A_PR_URL)?;
            let repo = RepoId {
                host: crate::git::remote::without_user(host).to_ascii_lowercase(),
                owner: owner.to_owned(),
                name: name.to_owned(),
            };
            return Ok(Self { repo, number });
        }
        if let Some((repo_name, n)) = text.split_once('#').filter(|(name, _)| !name.is_empty()) {
            let (owner, name) = repo_name.split_once('/').ok_or(FORMS)?;
            let host = repo.map_or("github.com", |repo| repo.host.as_str());
            let repo = RepoId {
                host: host.to_owned(),
                owner: owner.to_owned(),
                name: name.to_owned(),
            };
            return Ok(Self {
                repo,
                number: number(n).ok_or(FORMS)?,
            });
        }
        let number = number(text.trim_start_matches('#')).ok_or(FORMS)?;
        let repo =
            repo.ok_or("This session's folder has no repository on a forge: give the URL.")?;
        Ok(Self {
            repo: repo.clone(),
            number,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrState {
    Open,
    Draft,
    Merged,
    Closed,
}

impl PrState {
    /// The state as the PR tools' text names it.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }

    /// Whether it can still merge: a draft can too.
    pub(crate) fn is_open(self) -> bool {
        match self {
            Self::Open | Self::Draft => true,
            Self::Merged | Self::Closed => false,
        }
    }
}

/// What a PR's checks come to, together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rollup {
    /// It has none.
    None,
    Pending,
    Passing,
    Failing,
    /// An adapter didn't say.
    Unsaid,
}

/// What changes when anything about a PR does: its last update, its head
/// commit and, for one that changes several repositories, its head in each,
/// and its checks, which change none of those. A detail read with the
/// same key would read the same, except for what GitHub works out on its
/// own, such as whether it still merges cleanly: [`super::due::reads_as`]
/// compares that beside the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChangeKey {
    /// Empty when an adapter didn't say.
    pub(crate) updated_at: String,
    /// Empty when an adapter didn't say.
    pub(crate) head_oid: String,
    /// Each repository it changes, with its head there, when it changes
    /// more than one; empty when it changes one. `head_oid` is still the
    /// head in its own repository.
    pub(crate) repos: Vec<RepoHead>,
    pub(crate) rollup: Rollup,
}

impl ChangeKey {
    /// What the person saw of the heads of a PR that changes several
    /// repositories, which a merge or a pinned action must still find: a
    /// SHA-256, in 64 hex digits, of `head_oid` and each repository's head,
    /// which moves when any of them does. Their order, and the case of a
    /// commit id, say nothing. `None` for a PR that changes one repository,
    /// whose `head_oid` says it all.
    pub(crate) fn seen(&self) -> Option<String> {
        if self.repos.is_empty() {
            return None;
        }
        let mut heads: Vec<_> = self
            .repos
            .iter()
            .map(|each| (&each.owner, &each.name, each.head_oid.to_ascii_lowercase()))
            .collect();
        heads.sort_unstable();
        let mut digest = Sha256::new();
        digest.update(self.head_oid.to_ascii_lowercase());
        for (owner, name, head) in heads {
            // No owner, name or commit id holds a NUL or a newline.
            digest.update(format!("\n{owner}\0{name}\0{head}"));
        }
        Some(hex::encode(digest.finalize()))
    }
}

/// One of the repositories a PR changes, on the PR's host, and its head
/// there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RepoHead {
    pub(crate) owner: String,
    pub(crate) name: String,
    /// Empty when an adapter didn't say.
    pub(crate) head_oid: String,
}

/// What a cheap read tells of a PR: enough to tell whether it changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PrSummary {
    pub(crate) id: PrId,
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) state: PrState,
    pub(crate) change: ChangeKey,
    /// When it was opened, in unix seconds; `None` when the answer did not
    /// say.
    pub(crate) opened_at: Option<i64>,
    /// When it merged, in unix seconds; `None` while it has not, or when
    /// the answer did not say.
    pub(crate) merged_at: Option<i64>,
    /// Whether it merges cleanly, and where its review is; `None` when an
    /// adapter didn't say. Once it merged or closed, the first is
    /// [`Mergeable::Unknown`] and the second its last, and a list is told
    /// neither.
    pub(crate) mergeable: Option<Mergeable>,
    pub(crate) review: Option<Review>,
}

impl PrSummary {
    /// Whether the forge is still working out whether it merges.
    pub(crate) fn merge_undetermined(&self) -> bool {
        self.state.is_open() && self.mergeable == Some(Mergeable::Unknown)
    }

    /// [`Self::merged_at`] in unix milliseconds.
    pub(crate) fn merged_at_ms(&self) -> Option<u64> {
        let at = u64::try_from(self.merged_at?).ok()?;
        Some(at.saturating_mul(1000))
    }
}

/// Whether a PR's reviews let it merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Review {
    /// The repository asks for none, or none came.
    None,
    Required,
    ChangesRequested,
    Approved,
}

/// How one check stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CheckStatus {
    // In the order a detail lists them: what needs a look first.
    Failed,
    Running,
    Pending,
    Cancelled,
    Passed,
    Neutral,
    Skipped,
}

/// One check of a PR's head commit: a CI job, or a commit status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckRun {
    pub(crate) name: String,
    /// The CI workflow it ran in, if any.
    pub(crate) workflow: Option<String>,
    pub(crate) status: CheckStatus,
    /// Where it shows its log or result.
    pub(crate) url: Option<String>,
    /// Whether the base branch's protection requires it to pass before the
    /// PR merges; `None` when the read didn't say.
    pub(crate) required: Option<bool>,
}

/// Only providers that omit identity by design use the author as a fallback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Viewer {
    Login(String),
    Unspecified,
    Unavailable,
}

impl Viewer {
    pub(crate) fn login(&self) -> Option<&str> {
        match self {
            Self::Login(name) => Some(name),
            Self::Unspecified | Self::Unavailable => None,
        }
    }
}

/// Everything a full read tells of a PR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PrDetail {
    pub(crate) summary: PrSummary,
    pub(crate) author: String,
    pub(crate) head: String,
    pub(crate) base: String,
    /// Its description, as Markdown.
    pub(crate) body: String,
    /// These three are `None` when an adapter didn't say.
    pub(crate) additions: Option<u32>,
    pub(crate) deletions: Option<u32>,
    pub(crate) changed_files: Option<u32>,
    /// The first checks, those that need a look first; see
    /// [`Self::checks_total`].
    pub(crate) checks: Vec<CheckRun>,
    /// How many checks there are, which may be more than `checks` holds.
    pub(crate) checks_total: u32,
    /// GitHub Actions workflows still going with no job queued or running,
    /// as before their first job: their checks are still to come. With
    /// checks unread, one whose running jobs weren't read counts too.
    pub(crate) queued_workflows: u32,
    /// The head commit's check suites past those the read listed: any may
    /// be a queued workflow.
    pub(crate) unread_suites: u32,
    /// The newest comments and reviews, oldest first.
    pub(crate) posts: Vec<Post>,
    /// Comments and reviews older than `posts`, not read.
    pub(crate) older_posts: u32,
    /// The newest comment threads on lines of the code.
    pub(crate) threads: Vec<Thread>,
    /// Threads older than `threads`, not read.
    pub(crate) older_threads: u32,
    /// How its repository lets it merge, the viewer's default first.
    pub(crate) merge_methods: Vec<MergeMethod>,
    /// The login of the account that read it, whose own posts are not news
    /// to it.
    pub(crate) viewer: Viewer,
    /// Who merged it, once merged.
    pub(crate) merged_by: Option<String>,
    /// The commit its merge made on the base branch, once merged.
    pub(crate) merge_commit: Option<String>,
    /// What the forge that read it can do to it.
    pub(crate) actions: Vec<PullRequestActionKind>,
    /// What its adapter offers beyond `actions`.
    pub(crate) custom: CustomOffers,
}

/// What a forge's adapter offers a PR beyond the actions rho knows, and
/// what the forge will do to it on its own, as clients get them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CustomOffers {
    /// In the order a client shows them.
    pub(crate) actions: Vec<PullRequestCustomAction>,
    /// The groups of `actions`, each with at least one.
    pub(crate) groups: Vec<PullRequestCustomGroup>,
    pub(crate) scheduled: Vec<PullRequestScheduled>,
}

impl PrDetail {
    /// Whether it merges cleanly; an adapter that didn't say doesn't know.
    pub(crate) fn mergeable(&self) -> Mergeable {
        self.summary.mergeable.unwrap_or(Mergeable::Unknown)
    }

    /// How many checks the read left out, past the first ones it lists:
    /// how they stand is not known.
    pub(crate) fn unread_checks(&self) -> u32 {
        let read = u32::try_from(self.checks.len()).unwrap_or(u32::MAX);
        self.checks_total.saturating_sub(read)
    }

    /// Whether checks `checks` doesn't hold may still change how the
    /// checks stand: some weren't read, or a workflow's may still come.
    pub(crate) fn checks_to_come(&self) -> bool {
        self.unread_checks() > 0 || self.queued_workflows > 0 || self.unread_suites > 0
    }
}

/// Whether a PR merges cleanly into its base, as the forge last worked out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mergeable {
    Yes,
    Conflicting,
    /// Not worked out yet, or the PR is closed.
    Unknown,
}

/// A way a repository lets a PR merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MergeMethod {
    /// A merge commit.
    Merge,
    Squash,
    Rebase,
}

/// What someone said on a PR: a comment, a review, or a comment on a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Post {
    /// The forge's own name for it; empty when the read didn't ask.
    pub(crate) id: String,
    pub(crate) author: String,
    /// The author's standing in the repository, as GitHub names it (such as
    /// `OWNER`, `MEMBER` or `NONE`); `None` when the read didn't say.
    pub(crate) author_association: Option<String>,
    /// Where the forge serves the author's picture; `None` for a deleted
    /// account.
    pub(crate) avatar_url: Option<String>,
    /// Unix seconds.
    pub(crate) at: i64,
    /// Markdown; a review may have none.
    pub(crate) body: String,
    /// What a review decided; `None` for a comment.
    pub(crate) verdict: Option<Verdict>,
    /// Where it shows on the forge.
    pub(crate) url: String,
    /// Whether the forge keeps it from others who can read the PR: the
    /// user's own comment not sent yet, or a note for the project's members.
    pub(crate) restricted: bool,
}

/// What a review decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
}

/// Comments on one place in the code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Thread {
    /// The forge's own name for it.
    pub(crate) id: String,
    pub(crate) path: String,
    /// The line it is on. Absent for one on a whole file, or on a line that
    /// is gone.
    pub(crate) line: Option<u32>,
    /// Which version of the file the line counts in, when the forge says.
    /// Clients are told it only with a line.
    pub(crate) side: Option<ThreadSide>,
    pub(crate) state: ThreadState,
    /// The first comments, which start it, and the newest, oldest first
    /// and each once.
    pub(crate) comments: Vec<Post>,
    /// Comments between those, not read.
    pub(crate) more_comments: u32,
}

/// A version of a file that a pull request changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThreadSide {
    /// Before the pull request.
    Old,
    /// As the pull request makes it.
    New,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThreadState {
    Open,
    /// Open, on code that has changed since.
    Outdated,
    Resolved,
}

/// What one read asks one host: each branch's PR, each linked PR's summary,
/// and the full detail of each PR in `details`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FetchPlan {
    pub(crate) branches: Vec<BranchId>,
    pub(crate) links: Vec<PrId>,
    pub(crate) details: Vec<PrId>,
}

impl FetchPlan {
    pub(crate) fn is_empty(&self) -> bool {
        self.branches.is_empty() && self.links.is_empty() && self.details.is_empty()
    }

    /// Itself as plans that ask at most `size` things each, in order.
    pub(crate) fn chunks(self, size: usize) -> Vec<Self> {
        let mut branches = self.branches.into_iter();
        let mut links = self.links.into_iter();
        let mut details = self.details.into_iter();
        let next = || {
            let branches: Vec<_> = branches.by_ref().take(size).collect();
            let room = size - branches.len();
            let links: Vec<_> = links.by_ref().take(room).collect();
            let room = room - links.len();
            let plan = Self {
                branches,
                links,
                details: details.by_ref().take(room).collect(),
            };
            (!plan.is_empty()).then_some(plan)
        };
        std::iter::from_fn(next).collect()
    }

    /// Whether it looks any checkout up by its commit.
    pub(crate) fn goes_by_commit(&self) -> bool {
        self.branches
            .iter()
            .any(|branch| branch.head.oid().is_some())
    }
}

/// What a forge said to one [`FetchPlan`].
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Batch {
    pub(crate) budget: Option<Budget>,
    /// Each repository's default branch, which has no PR of its own.
    pub(crate) default_branches: Vec<(RepoId, Option<String>)>,
    /// Each branch's PR; a branch of a missing repository isn't here.
    pub(crate) branches: Vec<(BranchId, Found)>,
    /// Each linked PR, [`Found::None`] when there is no such PR.
    pub(crate) links: Vec<(PrId, Found)>,
    pub(crate) details: Vec<(PrId, Option<PrDetail>)>,
    /// Repositories the account can't see, or that don't exist, with what
    /// the forge said.
    pub(crate) missing: Vec<(RepoId, String)>,
    /// Each branch, and each linked or detailed PR, that failed alone, as
    /// from a forge that is asked for each on its own.
    pub(crate) failed_branches: Vec<(BranchId, ReadError)>,
    pub(crate) failed_prs: Vec<(PrId, ReadError)>,
    /// Why the next read may get no answer either: everything this one asked
    /// failed as it does when the forge is out of reach.
    pub(crate) out_of_reach: Option<ReadError>,
}

/// What a lookup found: a branch's PR, or a linked one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    // Boxed: a summary is far larger than the other variants
    // (`clippy::large_enum_variant`).
    Pr(Box<PrSummary>),
    None,
    /// The newest PRs it read, this many, all came from forks' branches of
    /// the same name: the repository's own may be older.
    OnlyForks(usize),
}

/// What a host's API allows its account before its limit resets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Budget {
    pub(crate) remaining: u32,
    /// Unix seconds.
    pub(crate) resets_at: i64,
    /// What the query that read this cost, in rate-limit points; `None`
    /// when the answer didn't say.
    pub(crate) cost: Option<u32>,
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
