//! What an adapter's `detail` answers.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize, Serializer};

use super::{
    answer::null_as_default, CommitId, CustomAvailability, MergeMethod, OrLater, Scheduled,
    Summary, Timestamp, WebUrl,
};

/// What `detail` answers: the summary's fields, as `summary` gives them, and
/// any of these.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Detail {
    // Read it with `read_detail`: serde loses a flattened field's name in
    // an error, and that puts it back.
    // `mergeable` and `review` are in both, so only the detail's are
    // written, and only `read_detail` reads the summary's.
    #[serde(flatten, serialize_with = "without_merge_state")]
    pub summary: Summary,
    /// The login that opened it. Absent for a deleted account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// The branch it merges from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// The branch it merges into.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Its description, in Markdown.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<String>")]
    pub body: String,
    /// Lines added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<u32>,
    /// Lines deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_files: Option<u32>,
    /// Absent when the adapter does not say, which is not the same as `none`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): remove forge_adapter::Detail::{review, mergeable}, which its summary has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    // `summary.mergeable` says whether it was absent.
    /// Absent when the adapter does not say, which is not the same as
    /// `undetermined`: after that, rho reads the detail again once the
    /// summary says.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Mergeable>")]
    pub mergeable: Mergeable,
    /// How the repository lets the account merge it, the default first. rho
    /// ignores a method it does not know.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<OrLater<MergeMethod>>>")]
    pub merge_methods: Vec<OrLater<MergeMethod>>,
    /// Its checks, each once, as they stand on its head commit. When there
    /// are too many to give, those that need a look first: failed, running,
    /// pending, cancelled.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<Check>>")]
    pub checks: Vec<Check>,
    /// How many checks it has. Absent: as many as `checks` holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_total: Option<u32>,
    /// Its newest comments and reviews, oldest first. Comments on lines of
    /// the code go in `threads`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<Post>>")]
    pub posts: Vec<Post>,
    /// How many comments and reviews are older than `posts`. Absent: 0.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<u32>")]
    pub older_posts: u32,
    /// Its newest threads on the code, oldest first.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<Thread>>")]
    pub threads: Vec<Thread>,
    /// How many threads are older than `threads`. Absent: 0.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<u32>")]
    pub older_threads: u32,
    /// The login the adapter read it as, whose own posts are not news to
    /// it. Empty when it couldn't tell this time: no post is news then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer: Option<String>,
    /// The login that merged it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_by: Option<String>,
    /// The commit it merged as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_commit: Option<CommitId>,
    /// Which of `describe`'s `custom_actions` the account can't do to it
    /// now, and why. One left out is available.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<CustomAvailability>>")]
    pub custom_actions: Vec<CustomAvailability>,
    /// What the forge will do to it on its own, such as a merge once its
    /// pipeline passes.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<Scheduled>>")]
    pub scheduled: Vec<Scheduled>,
}

/// Writes a detail's summary without the fields the detail has too.
fn without_merge_state<S: Serializer>(summary: &Summary, serializer: S) -> Result<S::Ok, S::Error> {
    let mut summary = summary.clone();
    summary.mergeable = None;
    summary.review = None;
    summary.serialize(serializer)
}

/// Where a pull request's review is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Review {
    /// No review is required or given.
    None,
    /// It still needs a review.
    Required,
    ChangesRequested,
    Approved,
}

/// Whether a pull request merges into its base without conflicts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Mergeable {
    Clean,
    Conflicting,
    /// The forge has not worked it out yet, or the pull request is closed.
    #[default]
    Undetermined,
}

/// One check on a pull request's head commit, such as a CI job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Check {
    pub name: String,
    pub status: CheckStatus,
    /// The workflow or pipeline it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    /// Its log or result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<WebUrl>,
    /// Whether it must pass before the pull request merges. Absent when the
    /// forge does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
}

/// Where a check is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckStatus {
    Failed,
    Running,
    /// Not started yet.
    Pending,
    Cancelled,
    Passed,
    /// Finished, and neither passed nor failed.
    Neutral,
    Skipped,
}

/// A comment, or a review.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Post {
    /// The same on every read, and unlike any other post's on the pull
    /// request. A forge that numbers comments and reviews apart needs a
    /// prefix, such as `review-7`.
    pub id: String,
    /// When it was written.
    pub at: Timestamp,
    /// The login that wrote it. Absent for a deleted account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// The author's tie to the repository, as the forge names it, such as
    /// `MEMBER`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_association: Option<String>,
    /// The author's picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<WebUrl>,
    /// In Markdown. A review may have none.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<String>")]
    pub body: String,
    /// What a review decided. Absent for a comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    /// Where it shows on the forge. Absent: the pull request's page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<WebUrl>,
    /// Whether not everyone who sees the pull request sees it, as a note for
    /// the project's members. rho then keeps it out of shared channels.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<bool>")]
    pub internal: bool,
}

/// What a review decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Verdict {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
}

/// Comments on one place in the code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Thread {
    /// The same on every read, and unlike any other thread's on the pull
    /// request.
    pub id: String,
    /// The file it is on, from the repository's root.
    pub path: String,
    /// The line it is on. Absent for one on a whole file, or on a line that
    /// is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Which version of the file `line` counts in. Absent when the forge
    /// doesn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<ThreadSide>,
    pub state: ThreadState,
    /// Its comments, oldest first. When there are too many to give, the
    /// ones that start it and the newest.
    pub comments: Vec<Post>,
    /// How many comments `comments` leaves out. Absent: 0.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<u32>")]
    pub more_comments: u32,
}

/// A version of a file that a pull request changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ThreadSide {
    /// The one before the pull request, which has the lines it removes.
    Old,
    /// The one the pull request makes.
    New,
}

/// Where a thread is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ThreadState {
    Open,
    /// Open, on code that has changed since.
    Outdated,
    Resolved,
}
