//! Durable execution of already-frozen workflow graphs.
//!
//! Planning and agent discovery do not occur in this module. CLI, tool, and
//! TUI owners can use [`WorkflowRunner`] and consume typed [`RuntimeEvent`]s.

#[path = "workflow_runtime/artifacts.rs"]
pub(super) mod artifacts;
#[path = "workflow_runtime/cancellation.rs"]
mod cancellation;
#[path = "workflow_runtime/checkout_gate.rs"]
mod checkout_gate;
#[path = "workflow_runtime/diagnostics.rs"]
mod diagnostics;
#[path = "workflow_runtime/drive_session.rs"]
mod drive_session;
#[path = "workflow_runtime/journal.rs"]
mod journal;
#[path = "workflow_runtime/prepared.rs"]
mod prepared;
#[path = "workflow_runtime/recovery.rs"]
mod recovery;
#[path = "workflow_runtime/runner.rs"]
mod runner;
#[path = "workflow_runtime/template.rs"]
mod template;
#[path = "workflow_runtime/types.rs"]
mod types;

pub(crate) use cancellation::{
    cancellation_request_acknowledged, cross_process_cancel_acknowledged,
    request_cross_process_cancel,
};
pub(crate) use checkout_gate::CheckoutGate;
pub(super) use prepared::AgentSession;
pub(crate) use prepared::{AgentInvocation, CommandInvocation};
pub(crate) use recovery::{preview_recovery, AttemptRecovery, ResetReason};
pub(crate) use runner::{RecoveryDecision, WorkflowObservation, WorkflowRunner};
pub(crate) use types::{
    CleanupCause, NodeExecutionRequest, NodeExecutionResult, NodeProgressReporter,
    NodeProgressUpdate, RuntimeError, RuntimeEvent, RuntimeSecurity, WorkflowActivitySnapshot,
    WorkflowExecutionFuture, WorkflowNodeExecutor,
};

#[cfg(test)]
#[path = "workflow_runtime/workflow_runtime_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "workflow_runtime/workflow_runtime_test_support.rs"]
pub(super) mod test_support;

#[cfg(test)]
#[path = "workflow_runtime/workflow_runtime_recovery_tests.rs"]
mod recovery_tests;
