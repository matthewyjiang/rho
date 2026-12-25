//! What rho reads from an adapter's stdout, except a pull request's detail
//! ([`super::Detail`]).

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use super::{
    CommitId, CustomAction, CustomGroup, LinkHost, Mergeable, OrLater, Repo, RepoHead, Review,
    Timestamp, WebUrl, PROTOCOL,
};

/// What `describe` answers: who the adapter is and what it can do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Description {
    /// The version of this format the adapter speaks: `1`.
    #[serde(deserialize_with = "this_protocol")]
    #[schemars(extend("const" = PROTOCOL))]
    pub protocol: u32,
    /// The forge's name, as rho shows it, such as `Gitea`.
    pub name: String,
    /// The optional verbs the adapter answers. rho ignores one it does not
    /// know.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<OrLater<OptionalVerb>>>")]
    pub verbs: Vec<OrLater<OptionalVerb>>,
    /// What the adapter's `act` can do. With none, and no `custom_actions`,
    /// rho never runs `act`.
    /// `merge` needs the verb `detail`, whose `merge_methods` rho offers.
    /// rho ignores an action it does not know.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<OrLater<ActionKind>>>")]
    pub actions: Vec<OrLater<ActionKind>>,
    /// What the forge can do that `actions` can't say, each with the id
    /// `act` gets back as `{"kind": "custom", "id": ...}`. rho keeps the
    /// first of two with one id.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<CustomAction>>")]
    pub custom_actions: Vec<CustomAction>,
    /// The menus `custom_actions` show in. `merge` need not be listed: it
    /// is the merge control, and listing it names its button.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<CustomGroup>>")]
    pub groups: Vec<CustomGroup>,
    /// The hosts of the forge's links to its pull requests, when they are
    /// not rho's forms on the forge's own host. rho asks `resolve` about a
    /// link on one of them. Needs the verb `resolve`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<LinkHost>>")]
    pub link_hosts: Vec<LinkHost>,
    /// A regular expression, of up to 512 characters, that the forge's
    /// bare ids for a pull request match whole, such as `PR-[0-9]+`. rho
    /// asks `resolve` about a reference it matches, trimmed. Needs the verb
    /// `resolve`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_pattern: Option<String>,
    /// What `branch` finds a pull request by. Absent: `branch`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Lookup>")]
    pub lookup: Lookup,
}

/// What an adapter's `branch` finds a pull request by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Lookup {
    /// The branch's name. rho asks `branch` only for a branch other than
    /// `origin`'s default.
    #[default]
    Branch,
    /// The branch's name or the commit, `head_oid`, for a forge whose
    /// reviews come from commits rather than branches. rho sends `head_oid`
    /// each time, and also asks for a detached head, without `branch`, and
    /// for the default branch, when the head has a commit `origin`'s
    /// default branch doesn't.
    Commit,
}

/// A verb an adapter may leave out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OptionalVerb {
    Detail,
    /// Reads what a pull request changes.
    Diff,
    Status,
    /// Turns a link or id of `link_hosts` or `reference_pattern` into a
    /// pull request.
    Resolve,
}

/// The `kind` of an action `act` can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ActionKind {
    Comment,
    Ready,
    Draft,
    Merge,
}

/// What `summary` answers, and `branch` when the branch has a pull request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Summary {
    /// The repository the pull request is in. Answering `summary` or
    /// `detail`, the one rho asked for, spelled as rho spelled it. Answering
    /// `branch`, it may be another on the same host, such as the one a fork
    /// was made from.
    pub repo: Repo,
    /// The pull request's number in `repo`.
    pub number: u32,
    pub title: String,
    /// Its page on the forge.
    pub url: WebUrl,
    pub state: PullRequestState,
    /// How its checks stand together. Absent when the adapter does not say,
    /// which is not the same as `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollup: Option<Rollup>,
    /// The commit its head branch is at. Required while it is open or a
    /// draft when the adapter can `merge`, and in each state the adapter
    /// offers a `pinned` custom action for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_oid: Option<CommitId>,
    /// When it last changed, which a new comment does too. rho reads the
    /// detail again when this, `head_oid` or `rollup` changes, or when
    /// `mergeable` says something else than the detail did, other than
    /// `undetermined`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_at: Option<Timestamp>,
    /// When it merged. Absent while it has not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_at: Option<Timestamp>,
    /// Whether it merges into its base, which a list of pull requests
    /// shows. Absent when the adapter does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mergeable: Option<Mergeable>,
    /// Where its review is, which a list of pull requests shows. Absent when
    /// the adapter does not say, which is not the same as `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    /// Each repository the pull request changes, each once, with its head
    /// there, when it changes more than one. Each `head_oid` is required
    /// when `head_oid` is. rho reads the detail again when any of them
    /// changes, and a pinned action is refused when any has moved.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<RepoHead>>")]
    pub repos: Vec<RepoHead>,
}

/// Where a pull request is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PullRequestState {
    Open,
    /// Open, and not ready for review.
    Draft,
    Merged,
    /// Closed without merging.
    Closed,
}

/// How a pull request's checks stand together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Rollup {
    /// It has no checks.
    None,
    /// Some have not finished, and none failed.
    Pending,
    Passing,
    Failing,
}

/// What `status` answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Status {
    /// The version of the adapter, or of the CLI it wraps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The accounts it is signed in to the host with. Empty when it is
    /// signed out.
    pub accounts: Vec<Account>,
}

/// An account an adapter is signed in with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Account {
    pub login: String,
    /// Whether the adapter uses this account. Absent: `true`.
    #[serde(default = "yes", deserialize_with = "null_as_yes")]
    #[schemars(with = "Option<bool>")]
    pub active: bool,
    /// Why the account does not work, for people. Absent when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What `act` answers: the forge took the action. A merge the forge put in
/// a queue counts, and the pull request stays open until it merges.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(extend("properties" = { "error": { "type": "null" } }))]
#[non_exhaustive]
pub struct Acted {}

/// What an adapter prints when it exits nonzero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Failure {
    pub error: AdapterError,
}

/// Why an adapter could not answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct AdapterError {
    /// rho reads a kind it does not know as `failed`.
    pub kind: OrLater<FailureKind>,
    /// What went wrong, for people. Never include a token.
    pub message: String,
}

/// What kind of failure it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FailureKind {
    /// The adapter has no sign-in for the host, or the forge refused it.
    SignedOut,
    /// The forge has no such repository or pull request, or the account
    /// can't see it.
    NotFound,
    /// Anything else.
    Failed,
}

/// Reads an optional field whose absence and `null` both mean its default.
pub(super) fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Option::deserialize(deserializer).map(Option::unwrap_or_default)
}

fn yes() -> bool {
    true
}

fn null_as_yes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Option::deserialize(deserializer).map(|active| active.unwrap_or(true))
}

pub(super) fn this_protocol<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let protocol = u32::deserialize(deserializer)?;
    if protocol == PROTOCOL {
        Ok(protocol)
    } else {
        Err(serde::de::Error::custom(format_args!(
            "the adapter speaks protocol {protocol}, and this rho speaks {PROTOCOL}"
        )))
    }
}
