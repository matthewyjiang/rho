//! Things that move through stages, such as a CI run or a deployment
//! pipeline.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    text::{line, lines, optional_line},
    Id, NODES_MAX, VERSIONS_MAX,
};
use crate::forge_adapter::{null_as_default, OrLater, Timestamp, WebUrl};

/// One pipeline and where everything in it is. Given again, it replaces all
/// that rho knew of it, its nodes too.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Flow {
    /// The same for the same pipeline on every read, never a single run.
    pub id: Id,
    /// On one line.
    #[serde(deserialize_with = "line")]
    pub title: String,
    /// Its page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<WebUrl>,
    /// When something in it last changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Timestamp>,
    /// Where it is as a whole, for what its nodes can't say, such as a run
    /// that failed before any stage began. Absent: rho works it out from
    /// them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<NodeState>,
    /// What to know about `state`. On one line.
    #[serde(
        default,
        deserialize_with = "optional_line",
        skip_serializing_if = "Option::is_none"
    )]
    pub note: Option<String>,
    /// What moved through it, such as commits, the newest first. It may
    /// leave some out, such as commits that never ran: a node's `behind`
    /// then says how far back it is. One that a node names and this leaves
    /// out shows by its id. At most 50, and no two have one `id`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<Version>>", length(max = VERSIONS_MAX))]
    pub versions: Vec<Version>,
    /// Its stages. At most 200, and no two have one `id`. Of a larger one,
    /// put several that passed, or that still wait for the stages before
    /// them, into one with `counts`, never one that failed, is off or waits
    /// for a person.
    #[schemars(length(max = NODES_MAX))]
    pub nodes: Vec<Node>,
}

/// Something that moves through a flow, such as a commit or a release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Version {
    /// Its id, such as the whole commit id.
    pub id: Id,
    /// What a client shows for it, such as the short commit id. On one
    /// line. Absent: `id`.
    #[serde(
        default,
        deserialize_with = "optional_line",
        skip_serializing_if = "Option::is_none"
    )]
    pub label: Option<String>,
    /// What it is, such as the commit's first line. On one line.
    #[serde(
        default,
        deserialize_with = "optional_line",
        skip_serializing_if = "Option::is_none"
    )]
    pub title: Option<String>,
    /// Who made it. On one line.
    #[serde(
        default,
        deserialize_with = "optional_line",
        skip_serializing_if = "Option::is_none"
    )]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<WebUrl>,
}

/// One stage of a flow, such as a CI job or an environment. `state`,
/// `version` and the rest are about the version in it now. One that stands
/// before it is in `next`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Node {
    /// The same for the same stage on every read.
    pub id: Id,
    /// On one line.
    #[serde(deserialize_with = "line")]
    pub name: String,
    pub state: NodeState,
    /// The stages directly before it, each by its `id`, or by a `group` for
    /// all the nodes of it. A name that is both is the node's. One that
    /// another already implies is allowed, and clients leave it out. They
    /// make no loop: leave out the one that closes it. Absent when none is
    /// before it.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<Vec<Id>>")]
    pub after: Vec<Id>,
    /// What it shows together with others. Set it for parallel jobs of one
    /// kind, such as the legs of a matrix: clients gather many alike under
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<Id>,
    /// The version in it now, by its `id` in `versions`, also when `state`
    /// is `waiting` or `blocked`: the one it waits for is in `next`. Absent
    /// when none is in it, or when the source does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Id>,
    /// How many versions `version` is behind the newest, 0 for the newest.
    /// Absent: clients count the entries before it in `versions`, and when
    /// it is not there, say only that it is older.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<u32>,
    /// The last version that passed it. The same as `version` when that
    /// passed before, so what fails now may not be the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_passed: Option<Id>,
    /// What to know about it, such as `3 of 812 tests failed`, without the
    /// state's name. On one line.
    #[serde(
        default,
        deserialize_with = "optional_line",
        skip_serializing_if = "Option::is_none"
    )]
    pub note: Option<String>,
    /// Since when it is in `state`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Timestamp>,
    /// When it began to work on `version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<Timestamp>,
    /// How much of it is done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    /// Its log or page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<WebUrl>,
    /// What it waits for, when `state` is `waiting` or `approval`. With a
    /// `next`, it goes there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<Wait>,
    /// The version that stands before it and is not in it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Next>,
    /// Whether its failure stops nothing. Absent: `false`.
    #[serde(default, deserialize_with = "null_as_default")]
    #[schemars(with = "Option<bool>")]
    pub optional: bool,
    /// Which try this is, 1 for the first. Absent when the source does not
    /// say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1))]
    pub attempt: Option<u32>,
    /// When it stands for many, such as hosts or regions, how many are in
    /// each state. `state` is still where it is as a whole.
    #[serde(
        default,
        deserialize_with = "null_as_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    #[schemars(
        with = "Option<BTreeMap<NodeState, u32>>",
        // schemars drops the keys' type.
        extend("propertyNames" = { "$ref": "#/$defs/NodeState" })
    )]
    pub counts: BTreeMap<NodeState, u32>,
}

/// Where a stage is.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NodeState {
    Failed,
    /// A person has to say yes.
    Approval,
    /// Someone switched it off.
    Disabled,
    Running,
    /// It will start by itself.
    Waiting,
    /// It can't start, because a stage before it did not pass.
    Blocked,
    Cancelled,
    Passed,
    /// It was not wanted this time.
    Skipped,
    Unknown,
}

/// A version that stands before a stage, while an older one or none is in
/// it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Next {
    /// Where that version is, such as `approval`.
    pub state: NodeState,
    /// By its `id` in `versions`. Absent when the source does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Id>,
    /// What to know about it, such as `16 versions wait here`. On one line.
    #[serde(
        default,
        deserialize_with = "optional_line",
        skip_serializing_if = "Option::is_none"
    )]
    pub note: Option<String>,
    /// Since when it is in `state`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<Wait>,
}

/// What a version waits for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Wait {
    /// rho reads a word it does not know as a wait whose reason the source
    /// does not say.
    #[serde(rename = "for")]
    pub reason: OrLater<WaitFor>,
    /// When it ends, if that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Timestamp>,
    /// Who can end it, such as the reviewers. On one line each.
    #[serde(
        default,
        deserialize_with = "lines",
        skip_serializing_if = "Vec::is_empty"
    )]
    #[schemars(with = "Option<Vec<String>>")]
    pub who: Vec<String>,
    /// How many approvals it needs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub want: Option<u32>,
    /// How many approvals it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub have: Option<u32>,
    /// The name of the window, the lock or the check. On one line.
    #[serde(
        default,
        deserialize_with = "optional_line",
        skip_serializing_if = "Option::is_none"
    )]
    pub what: Option<String>,
}

/// What ends a wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WaitFor {
    /// Someone has to say yes.
    Person,
    /// A timer.
    Time,
    /// The hours in which it may deploy.
    Window,
    /// Another run that is ahead of it.
    Turn,
    /// A free machine to run on.
    Machine,
    /// An alarm or a gate.
    Check,
}

/// How much of a stage is done, from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "f64", into = "f64")]
#[schemars(with = "f64", extend("minimum" = 0, "maximum" = 1))]
pub struct Progress(f64);

impl Progress {
    pub fn fraction(self) -> f64 {
        self.0
    }
}

/// A number that is no [`Progress`].
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{0} is not between 0 and 1")]
pub struct InvalidProgress(f64);

impl TryFrom<f64> for Progress {
    type Error = InvalidProgress;

    fn try_from(fraction: f64) -> Result<Self, InvalidProgress> {
        if (0.0..=1.0).contains(&fraction) {
            Ok(Self(fraction))
        } else {
            Err(InvalidProgress(fraction))
        }
    }
}

impl From<Progress> for f64 {
    fn from(progress: Progress) -> Self {
        progress.0
    }
}
