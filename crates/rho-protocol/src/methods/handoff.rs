//! Context handoffs: a compaction that keeps nothing provider-native and
//! ends by moving the session onto another model or runtime, so the next
//! one starts from a summary it can read.
//!
//! A handoff is a [`super::SessionEvent::Compaction`] whose trigger is
//! [`super::CompactionTrigger::Handoff`]; [`super::SessionEvent::Handoff`]
//! and [`super::TreeRowContent::Handoff`] say what it moved between.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AgentRuntime, ModelRef, PermissionMode};

/// What a handoff moved the session between, and the permission mode it
/// changed to make the move, if any. [`super::SessionEvent::Handoff`] and
/// [`super::TreeRowContent::Handoff`] carry it, so a client draws a live
/// handoff and a saved one from the same value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Handoff {
    /// What ran the session's turns before it.
    pub from: HandoffSide,
    /// What runs them after it. Equal to `from` for a handoff that keeps
    /// the session's model and only starts it over from a summary.
    pub to: HandoffSide,
    /// The permission mode the session moved to because `to`'s runtime
    /// cannot run the one it had; absent when the mode stayed. A client
    /// shows it with the handoff, so the person sees the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionModeChange>,
}

impl Handoff {
    /// A handoff from `from` to `to` that keeps the permission mode.
    pub fn new(from: HandoffSide, to: HandoffSide) -> Self {
        Self {
            from,
            to,
            permission_mode: None,
        }
    }

    /// The same handoff, having moved the permission mode as `change` says.
    pub fn with_permission_mode(mut self, change: PermissionModeChange) -> Self {
        self.permission_mode = Some(change);
        self
    }
}

/// One side of a [`Handoff`]: a runtime and the model it runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HandoffSide {
    pub runtime: AgentRuntime,
    /// Absent when another runtime's agent runs on its own default model
    /// and rho does not know which.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
}

impl HandoffSide {
    /// Builds it from each of its fields.
    pub fn new(runtime: AgentRuntime, model: Option<ModelRef>) -> Self {
        Self { runtime, model }
    }
}

/// The permission mode a handoff moved the session from and to. The daemon
/// moves it only when the runtime the session hands off to cannot run its
/// mode, and only to the closest stricter mode that runtime takes, never a
/// looser one; with no such mode, it refuses the handoff with
/// [`crate::ErrorCode::PermissionModeUnsupported`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PermissionModeChange {
    pub from: PermissionMode,
    pub to: PermissionMode,
}

impl PermissionModeChange {
    /// Builds it from each of its fields.
    pub fn new(from: PermissionMode, to: PermissionMode) -> Self {
        Self { from, to }
    }
}

/// The `data` of a [`crate::ErrorCode::PermissionModeUnsupported`] error:
/// the runtime the session would hand off to, the session's permission mode,
/// and every mode that runtime takes, each looser than the session's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PermissionModeUnsupported {
    pub runtime: AgentRuntime,
    pub permission_mode: PermissionMode,
    /// The modes `runtime` takes, each once.
    pub admitted: Vec<PermissionMode>,
}

impl PermissionModeUnsupported {
    /// Builds it from each of its fields.
    pub fn new(
        runtime: AgentRuntime,
        permission_mode: PermissionMode,
        admitted: Vec<PermissionMode>,
    ) -> Self {
        Self {
            runtime,
            permission_mode,
            admitted,
        }
    }
}
