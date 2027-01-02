//! On-demand reports about a loaded session, for a frontend's overlays.
//!
//! [`SESSION_REPORT`] answers one as [`SessionReportData`], defined in one
//! module per report.

mod compaction;
mod context;
mod hooks;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use compaction::{
    CompactionCheck, CompactionContextSize, CompactionExtent, CompactionReread, CompactionRun,
    CompactionRunOutcome, CompactionRunTrigger, CompactionSize, CompactionSkipReason,
    CompactionThreshold, CompactionTier, CompletedCompactions, SessionCompactionReport,
    SummaryRequestPath,
};
pub use context::{
    ContextBasis, ContextMessageKind, ContextMessagePart, ContextPromptPart, ContextToolResultPart,
    ContextToolSchemaPart, PromptSourceKind, SessionContextReport, ToolSchemaOrigin,
};
pub use hooks::{
    HookActivityRecord, HookContract, HookEvent, HookOutcome, HookStatus, HookTools, HookWarning,
    InvalidHooksFile, MissingHook, SessionHooksReport, SkippedHooksFile,
};

use super::SessionId;

/// A report [`SESSION_REPORT`] reads. Protocol minors may add reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionReport {
    /// What fills the model's context window on the next request, by
    /// source.
    Context,
    /// The session's hooks files read again, checked against the hooks the
    /// session runs, and their recent activity. Reading it leaves the
    /// session's hooks as they are; [`super::SESSION_HOOKS_RELOAD`] reloads
    /// them.
    Hooks,
    /// The session's compaction settings as token counts, what its
    /// compactions removed, and what the latest one did and cost.
    Compaction,
}

/// Read a report about a loaded session, between its turns. An unloaded
/// session is [`crate::ErrorCode::SessionNotLoaded`]; one with a turn or a
/// change under way is [`crate::ErrorCode::SessionBusy`], since a report
/// reads what a turn is changing.
pub const SESSION_REPORT: &str = "rho/session/report";

/// Params of [`SESSION_REPORT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionReportParams {
    pub session: SessionId,
    pub report: SessionReport,
}

impl SessionReportParams {
    /// Builds it from each of its fields.
    pub fn new(session: SessionId, report: SessionReport) -> Self {
        Self { session, report }
    }
}

/// Result of [`SESSION_REPORT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionReportResponse {
    /// The report the params asked for.
    pub report: SessionReportData,
}

impl SessionReportResponse {
    /// Builds it from each of its fields.
    pub fn new(report: SessionReportData) -> Self {
        Self { report }
    }
}

/// One report's data, tagged by the [`SessionReport`] it answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionReportData {
    /// [`SessionReport::Context`].
    Context(SessionContextReport),
    /// [`SessionReport::Hooks`].
    Hooks(SessionHooksReport),
    /// [`SessionReport::Compaction`].
    // Boxed: it is several times the size of the other reports.
    Compaction(Box<SessionCompactionReport>),
    /// A report a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[cfg(test)]
#[path = "inspect_tests.rs"]
mod tests;
