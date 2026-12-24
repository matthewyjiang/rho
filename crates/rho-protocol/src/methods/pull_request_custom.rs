//! A forge's own actions on a pull request, which its adapter offers beyond
//! comment, ready, draft and merge, and the steps the forge will take on
//! its own: what [`super::PullRequestDetail`] carries of them. The daemon
//! knows none of them; a client shows each from its fields and does it with
//! [`super::ForgePullRequestAction::Custom`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One action the forge offers for a pull request, in the order a client
/// shows them: the lowest `order` first, then the forge's own order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PullRequestCustomAction {
    /// The forge's name for it, which [`super::FORGE_ACT`] takes back.
    pub id: String,
    /// What its button says.
    pub label: String,
    /// What it does, for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Whether it acts only at the head the person saw: a client sends the
    /// [`super::PullRequestSummary::head_oid`] it shows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Whether it can't be undone or skips a safeguard, so a client asks
    /// before doing it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive: bool,
    /// Whether the forge lets the reader do it now. A client shows one that
    /// isn't, with `reason`, and does not do it.
    pub available: bool,
    /// Why it isn't available, for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The id of the group of [`super::PullRequestDetail::custom_groups`] it
    /// shows in, or [`PULL_REQUEST_MERGE_GROUP`]. Absent: on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Where it goes in its place, lowest first. In
    /// [`PULL_REQUEST_MERGE_GROUP`] the merge methods are at 0, so one
    /// below 0 comes before them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub order: i32,
}

impl PullRequestCustomAction {
    /// An action available now, on its own, at order 0, that is neither
    /// pinned nor destructive, with no description.
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            description: None,
            pinned: false,
            destructive: false,
            available: true,
            reason: None,
            group: None,
            order: 0,
        }
    }
}

/// The group whose actions a client shows in one control with
/// [`super::PullRequestDetail::merge_methods`]. It may have no entry in
/// [`super::PullRequestDetail::custom_groups`], which then has no label of
/// its own.
pub const PULL_REQUEST_MERGE_GROUP: &str = "merge";

/// A menu of custom actions, such as a split button. Only one with an
/// action is sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PullRequestCustomGroup {
    pub id: String,
    /// What the menu's button says.
    pub label: String,
    /// Where it goes among the groups and the actions on their own, lowest
    /// first.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub order: i32,
}

impl PullRequestCustomGroup {
    pub fn new(id: impl Into<String>, label: impl Into<String>, order: i32) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            order,
        }
    }
}

/// A step the forge will take on its own, such as a merge once the
/// pipeline passes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PullRequestScheduled {
    /// What it will do, for people.
    pub label: String,
    /// When it was set, in unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    /// The login that set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// The id of the custom action that cancels it, one the detail lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel: Option<String>,
}

impl PullRequestScheduled {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            since: None,
            by: None,
            cancel: None,
        }
    }
}

fn is_zero(order: &i32) -> bool {
    *order == 0
}
