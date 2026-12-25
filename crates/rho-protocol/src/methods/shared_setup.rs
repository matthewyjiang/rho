//! A person's shared settings. Unlike the one-time copy, these records can
//! arrive more than once, out of order, and from several machines.

use std::{collections::BTreeSet, num::NonZeroU64};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{DaemonId, ModelSelection, SettingChange, SettingKey, SettingSpec};

/// Read this machine's values, even before sharing, and subscribe to [`SHARED_CHANGED`].
pub const SHARED_GET: &str = "rho/shared/get";
/// Start sharing here without publishing or replacing any settings.
pub const SHARED_START: &str = "rho/shared/start";
/// Leave the shared setup.
pub const SHARED_STOP: &str = "rho/shared/stop";
/// Make one change for all machines, or deliver that same change here.
pub const SHARED_SET: &str = "rho/shared/set";
/// Use the shared value here. Only this call can approve its effects.
pub const SHARED_FOLLOW: &str = "rho/shared/follow";
/// Set an override on this machine alone.
pub const SHARED_ONLY_HERE: &str = "rho/shared/only_here";
/// Read [`SHARED_GET`] again; this machine's view changed.
pub const SHARED_CHANGED: &str = "rho/shared/changed";
/// Exchange records over a linked machine's own connection, never a frontend's.
pub const MESH_SHARED_EXCHANGE: &str = "rho/mesh/shared/exchange";

/// A machine gets a fresh random generation each time it joins. Delayed
/// overrides and stops for a previous generation cannot target this one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedWriter {
    pub machine: DaemonId,
    pub generation: String,
}

impl SharedWriter {
    pub fn new(machine: DaemonId, generation: String) -> Self {
        Self {
            machine,
            generation,
        }
    }
}

/// One entry per writer that has changed this item. Absence means zero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedCount {
    pub writer: SharedWriter,
    pub count: NonZeroU64,
}

impl SharedCount {
    pub fn new(writer: SharedWriter, count: NonZeroU64) -> Self {
        Self { writer, count }
    }
}

/// The complete value of an item, in key order. Each member appears once,
/// even if unset ([`SettingChange::Reset`]). No record means the machines
/// are keeping separate values, not that a setting was reset.
pub type SharedValue = Vec<SettingChange>;

/// The value a person saw here. The revision changes when this machine
/// follows a record or pins an override, even one with the same value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedLocal {
    pub value: SharedValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

impl SharedLocal {
    pub fn new(value: SharedValue, revision: Option<String>) -> Self {
        Self { value, revision }
    }
}

/// Whether ordered values would have the same effect with these defaults.
/// Display only: a reset and an explicit default remain different choices.
/// A setting of [`crate::ConfigSchemaAnswer::automatic`] has no default to
/// compare a reset with, so there the two always differ.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): remove same_shared_effect; only the machine knows what a reset leaves an automatic setting at.
pub fn same_shared_effect(a: &SharedValue, b: &SharedValue, specs: &[SettingSpec]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a, b) {
            (SettingChange::Set { key, value }, SettingChange::Reset { key: other })
            | (SettingChange::Reset { key: other }, SettingChange::Set { key, value }) => {
                key == other
                    && specs
                        .iter()
                        .any(|s| s.key == *key && s.default.as_ref() == Some(value))
            }
            _ => a == b,
        })
}

/// One change stamped once, wherever it is delivered. `item` is a setting
/// key, or the group's leading key (threshold, permission mode or model).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedRecord {
    pub item: SettingKey,
    pub value: SharedValue,
    pub writer: SharedWriter,
    pub counts: Vec<SharedCount>,
    /// Machines this copy came through. The receiver adds the authenticated
    /// sender itself, never relying on the sender to name itself.
    pub through: BTreeSet<DaemonId>,
}

impl SharedRecord {
    /// Records carry counts in writer order. A better route isn't a new change.
    pub fn same_change(&self, other: &Self) -> bool {
        self.item == other.item
            && self.writer == other.writer
            && self.value == other.value
            && self.counts == other.counts
    }

    /// The same change or its causal successor. Equal clocks alone don't
    /// establish identity after restoring a home.
    pub fn covers(&self, other: &Self) -> bool {
        if self.counts == other.counts {
            return self.same_change(other);
        }
        self.item == other.item
            && other.counts.iter().all(|old| {
                self.counts
                    .iter()
                    .any(|c| c.writer == old.writer && c.count >= old.count)
            })
    }

    pub fn new(
        item: SettingKey,
        value: SharedValue,
        writer: SharedWriter,
        counts: Vec<SharedCount>,
    ) -> Self {
        Self {
            item,
            value,
            writer,
            counts,
            through: BTreeSet::new(),
        }
    }
}

/// This machine's view. An unusable record stays in `records`, not in the file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedItem {
    pub item: SettingKey,
    /// Absent if this machine doesn't know the setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<SharedLocal>,
    /// All concurrent changes, not just the one that arrived last.
    pub records: Vec<SharedRecord>,
    pub status: SharedStatus,
    /// One assessment per distinct value. Never forwarded to another machine.
    pub choices: Vec<SharedChoice>,
    /// This machine joined with a different value and hasn't answered yet.
    pub unanswered: bool,
}

impl SharedItem {
    pub fn new(
        item: SettingKey,
        local: Option<SharedLocal>,
        records: Vec<SharedRecord>,
        status: SharedStatus,
    ) -> Self {
        Self {
            item,
            local,
            records,
            status,
            choices: Vec::new(),
            unanswered: false,
        }
    }
}

/// A proposal as assessed on this machine. None means it cannot be
/// assessed here, unlike Some([]), which needs no additional approval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedChoice {
    pub value: SharedValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allows: Option<Vec<SharedEffect>>,
}

impl SharedChoice {
    pub fn new(value: SharedValue, allows: Option<Vec<SharedEffect>>) -> Self {
        Self { value, allows }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SharedEffect {
    Mode {
        key: SettingKey,
        from: String,
        to: String,
    },
    Classifier {
        key: SettingKey,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<Box<SharedClassifier>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<Box<SharedClassifier>>,
    },
    Endpoint {
        key: SettingKey,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
    /// An app that cannot show an effect must ask for an update, never
    /// offer approval. Follow refuses an unknown effect.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedClassifier {
    pub model: ModelSelection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// Authentication method, never a credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_threshold_percent: Option<u8>,
}

impl SharedClassifier {
    pub fn new(model: ModelSelection, reasoning: Option<String>, auth: Option<String>) -> Self {
        Self {
            model,
            reasoning,
            auth,
            kind: None,
            allow_threshold_percent: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SharedStatus {
    Separate,
    Following,
    Override,
    Conflict,
    ApprovalRequired,
    UpdateRequired,
    SignInRequired {
        provider: String,
    },
    Invalid {
        message: String,
    },
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedGetParams {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedStartParams {}

/// A known participant and whether this machine has received its setup
/// since joining, even if there were no records or all were refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedMachine {
    pub writer: SharedWriter,
    pub received: bool,
}

impl SharedMachine {
    pub fn new(writer: SharedWriter, received: bool) -> Self {
        Self { writer, received }
    }
}

/// Result of [`SHARED_GET`] and [`SHARED_START`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedSetup {
    /// Absent when sharing is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writer: Option<SharedWriter>,
    pub settings: SharedSettings,
    /// This writer if active, and every linked machine last known to share,
    /// even restricted or sleeping ones. Listing grants no right to stop one.
    pub machines: Vec<SharedMachine>,
    /// Peers that said they do not share since connecting.
    pub not_syncing: Vec<DaemonId>,
    /// Peers connected now whose rho can't share. One in `machines` stays
    /// only there, so no peer is in two of the lists; one in none of them is
    /// unknown.
    pub needs_update: Vec<DaemonId>,
    pub can_undo: bool,
    /// What [`SharedStopParams::undo`] would do now. Present, with nothing
    /// in it, when that would put nothing back. Absent while `can_undo` is
    /// false, which it is from seven days after the start, while the
    /// settings can't be read, and from a daemon that doesn't name
    /// [`super::DaemonFeature::SharedChecks`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<SharedRestore>,
    /// The starts in `machines` that this machine holds a stop for, also
    /// after it stopped itself: each stops once it hears of it, if it lets
    /// the stop in. One that is connected and stays listed hasn't answered
    /// yet, or refused. A daemon that doesn't name
    /// [`super::DaemonFeature::SharedChecks`] leaves it out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stopping: Vec<SharedWriter>,
}

/// What a restore would do here now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedRestore {
    /// What it would allow that isn't allowed now, as in
    /// [`SharedChoice::allows`]. An app that can't show one of them doesn't
    /// offer the restore.
    pub allows: Vec<SharedEffect>,
}

impl SharedRestore {
    pub fn new(allows: Vec<SharedEffect>) -> Self {
        Self { allows }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SharedSettings {
    Available {
        items: Vec<SharedItem>,
    },
    Unavailable {
        reason: SharedUnavailable,
    },
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SharedUnavailable {
    Saving,
    Displaced {
        message: String,
    },
    Unreadable {
        message: String,
    },
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl SharedSetup {
    pub fn items(&self) -> Option<&[SharedItem]> {
        match &self.settings {
            SharedSettings::Available { items } => Some(items),
            SharedSettings::Unavailable { .. } | SharedSettings::Unknown => None,
        }
    }

    pub fn new(writer: Option<SharedWriter>, items: Vec<SharedItem>) -> Self {
        let machines = writer
            .iter()
            .cloned()
            .map(|w| SharedMachine::new(w, /*received*/ true))
            .collect();
        Self {
            writer,
            settings: SharedSettings::Available { items },
            not_syncing: Vec::new(),
            needs_update: Vec::new(),
            machines,
            can_undo: false,
            restore: None,
            stopping: Vec::new(),
        }
    }
}

/// `writer` is the receiving machine's current writer in both cases.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SharedSetParams {
    /// Stamp a change against all counts the person saw, concatenating
    /// concurrent records' counts without removing duplicates. Refuse
    /// a stale view with [`crate::ErrorCode::ConfigConflict`].
    Edit {
        writer: SharedWriter,
        item: SettingKey,
        seen: Vec<SharedCount>,
        value: SharedValue,
        /// Required when publishing this machine's displayed value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        local: Option<SharedLocal>,
    },
    /// Pass on the same change without approval or advancing counts.
    Deliver {
        writer: SharedWriter,
        record: SharedRecord,
    },
}

/// What [`SHARED_SET`]'s params carry: [`SharedSetParams`], flat, and what
/// that enum's published variants cannot take in a protocol minor. Sent with
/// [`super::SharedSetQueried`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): fold SharedSetQuery::replaces into SharedSetParams::Edit and remove SharedSetQuery, SharedSetQueried and SettingsService::shared_set_query.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedSetQuery {
    #[serde(flatten)]
    pub params: SharedSetParams,
    /// The value here that the person saw, whatever an edit publishes: if
    /// this machine's value or its revision is another now, the edit is
    /// refused with [`crate::ErrorCode::ConfigConflict`] and
    /// [`SharedMoved::Local`]. Absent, nothing is checked. A delivery that
    /// carries it is refused. A daemon that doesn't name
    /// [`super::DaemonFeature::SharedChecks`] ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<SharedLocal>,
}

impl SharedSetQuery {
    pub fn new(params: SharedSetParams, replaces: Option<SharedLocal>) -> Self {
        Self { params, replaces }
    }
}

impl From<SharedSetParams> for SharedSetQuery {
    fn from(params: SharedSetParams) -> Self {
        Self::new(params, /*replaces*/ None)
    }
}

/// Follow exactly these records, replacing exactly this local value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedFollowParams {
    pub writer: SharedWriter,
    pub item: SettingKey,
    pub seen: Vec<SharedRecord>,
    pub local: SharedLocal,
    pub allows: Vec<SharedEffect>,
}

impl SharedFollowParams {
    pub fn new(
        writer: SharedWriter,
        item: SettingKey,
        seen: Vec<SharedRecord>,
        local: SharedLocal,
        allows: Vec<SharedEffect>,
    ) -> Self {
        Self {
            writer,
            item,
            seen,
            local,
            allows,
        }
    }
}

/// `ConfigConflict` error data: what is no longer as the person saw it. From
/// [`SHARED_FOLLOW`], and from [`SHARED_SET`] and [`SHARED_STOP`] where they
/// check it ([`SharedSetQuery::replaces`], [`SharedStopParams::allows`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SharedMoved {
    Shared,
    Local,
    Allows,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Pin `value` here only if both the shared counts and local value still match.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedOnlyHereParams {
    pub writer: SharedWriter,
    pub item: SettingKey,
    pub seen: Vec<SharedCount>,
    pub local: SharedLocal,
    pub value: SharedValue,
}

impl SharedOnlyHereParams {
    pub fn new(
        writer: SharedWriter,
        item: SettingKey,
        seen: Vec<SharedCount>,
        local: SharedLocal,
        value: SharedValue,
    ) -> Self {
        Self {
            writer,
            item,
            seen,
            local,
            value,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedStopParams {
    pub writer: SharedWriter,
    /// Restore unchanged settings here instead of keeping current values.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undo: bool,
    /// Other machines the person asked to stop, including sleeping ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop_others: Vec<SharedWriter>,
    /// With `undo`, what the person was shown that it allows
    /// ([`SharedSetup::restore`]), empty when that was nothing. If it would
    /// allow anything else now, it is refused with
    /// [`crate::ErrorCode::ConfigConflict`] and [`SharedMoved::Allows`]:
    /// nothing is written, and this machine goes on sharing. Absent, as from
    /// an app that doesn't know the field, nothing is checked. A daemon that
    /// doesn't name [`super::DaemonFeature::SharedChecks`] ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allows: Option<Vec<SharedEffect>>,
}

impl SharedStopParams {
    pub fn new(writer: SharedWriter) -> Self {
        Self {
            writer,
            undo: false,
            stop_others: Vec::new(),
            allows: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedStopResponse {
    /// Items an undo left alone because they changed since sharing started.
    pub skipped: Vec<SettingKey>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedChangedParams {}

/// A delayed stop affects only the named generation and always keeps local values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedStopRequest {
    pub target: SharedWriter,
    pub through: BTreeSet<DaemonId>,
}

impl SharedStopRequest {
    pub fn new(target: SharedWriter) -> Self {
        Self {
            target,
            through: BTreeSet::new(),
        }
    }
}

/// Params and result of [`MESH_SHARED_EXCHANGE`]. Neither direction carries
/// local settings or pending reasons. A stopped machine can still pass on stops.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedExchange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writer: Option<SharedWriter>,
    pub records: Vec<SharedRecord>,
    pub stops: Vec<SharedStopRequest>,
}

#[cfg(test)]
#[path = "shared_setup_tests.rs"]
mod tests;
