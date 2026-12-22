//! What rho reads from an adapter's stdout, except a pull request's detail
//! ([`super::Detail`]).

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use super::{CommitId, OrLater, Timestamp, WebUrl, PROTOCOL};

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
    /// What the adapter's `act` can do. With none, rho never runs `act`.
    /// `merge` needs the verb `detail`, whose `merge_methods` rho offers.
    /// rho ignores an action it does not know.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<OrLater<ActionKind>>>")]
    pub actions: Vec<OrLater<ActionKind>>,
}

/// A verb an adapter may leave out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OptionalVerb {
    Detail,
    Status,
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
    /// The pull request. Answering `summary` or `detail`, the one rho asked
    /// for, spelled as rho spelled it.
    pub id: PullRequest,
    pub title: String,
    /// Its page on the forge.
    pub url: WebUrl,
    pub state: PullRequestState,
    /// How its checks stand together. Absent when the adapter does not say,
    /// which is not the same as `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollup: Option<Rollup>,
    /// The commit its head branch is at. Required while it is open or a
    /// draft when the adapter can `merge`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_oid: Option<CommitId>,
    /// When it last changed, which a new comment does too. rho reads the
    /// detail again when this, `head_oid` or `rollup` changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_at: Option<Timestamp>,
    /// When it merged. Absent while it has not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_at: Option<Timestamp>,
}

/// Which pull request an answer is about. It names no host: rho knows which
/// one it asked.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PullRequest {
    /// The repository's owner. It may contain `/`.
    pub owner: String,
    /// The repository's name.
    pub name: String,
    /// The pull request's number in its repository.
    pub number: u32,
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
