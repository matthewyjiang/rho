//! A person's shared settings. Unlike the one-time copy, these records can
//! arrive more than once, out of order, and from several machines.

use std::{collections::BTreeSet, num::NonZeroU64};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{DaemonId, SettingChange, SettingKey};

/// Read this machine's values, even before sharing, and subscribe to [`SHARED_CHANGED`].
pub const SHARED_GET: &str = "rho/shared/get";
/// Start sharing here without publishing or replacing any settings.
pub const SHARED_START: &str = "rho/shared/start";
/// Leave the shared setup.
pub const SHARED_STOP: &str = "rho/shared/stop";
/// Make one change for all machines, or deliver that same change here.
pub const SHARED_SET: &str = "rho/shared/set";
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

/// Permission to replace this exact local value on this machine only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedOverride {
    pub target: SharedWriter,
    pub seen: SharedLocal,
}

impl SharedOverride {
    pub fn new(target: SharedWriter, seen: SharedLocal) -> Self {
        Self { target, seen }
    }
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
    /// Includes unfulfilled replacements carried forward for sleeping machines.
    pub overrides: Vec<SharedOverride>,
    /// Machines this copy came through. The receiver adds the authenticated
    /// sender itself, never relying on the sender to name itself.
    pub through: BTreeSet<DaemonId>,
}

impl SharedRecord {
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
            overrides: Vec::new(),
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

/// Result of [`SHARED_GET`] and [`SHARED_START`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SharedSetup {
    /// Absent when sharing is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writer: Option<SharedWriter>,
    pub items: Vec<SharedItem>,
    /// This machine and the last known writers of sharing peers, even offline.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub machines: Vec<SharedWriter>,
    /// This machine can still restore values with `undo` when stopping.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_undo: bool,
}

impl SharedSetup {
    pub fn new(writer: Option<SharedWriter>, items: Vec<SharedItem>) -> Self {
        let machines = writer.iter().cloned().collect();
        Self {
            writer,
            items,
            machines,
            can_undo: false,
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
    /// a stale view with [`crate::ErrorCode::ConfigConflict`]. To approve a
    /// sensitive change here, include this machine and its current local
    /// value in this edit’s `overrides`. An inherited entry is not approval.
    Edit {
        writer: SharedWriter,
        item: SettingKey,
        seen: Vec<SharedCount>,
        value: SharedValue,
        overrides: Vec<SharedOverride>,
    },
    /// A person delivers or approves an already stamped record. Do not
    /// advance any count or treat a concurrent change as a replacement.
    /// If its override for this machine is stale, a sensitive change
    /// still needs approval: use `Edit` with the current local value.
    Deliver {
        writer: SharedWriter,
        record: SharedRecord,
    },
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
}

impl SharedStopParams {
    pub fn new(writer: SharedWriter) -> Self {
        Self {
            writer,
            undo: false,
            stop_others: Vec::new(),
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
