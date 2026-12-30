//! Durable execution of already-frozen workflow graphs.
//!
//! Planning and agent discovery do not occur in this module. CLI, tool, and
//! TUI owners can use [`WorkflowRunner`] and consume typed [`RuntimeEvent`]s.

pub mod artifacts;
mod cancellation;
mod checkout_gate;
mod diagnostics;
mod drive_session;
mod journal;
mod prepared;
mod recovery;
mod runner;
mod template;
mod types;

pub use cancellation::{
    cancellation_request_acknowledged, cross_process_cancel_acknowledged,
    request_cross_process_cancel,
};
use checkout_gate::CheckoutGate;
pub use drive_session::interrupt_run;
pub use prepared::AgentSession;
pub use prepared::{AgentInvocation, CommandInvocation};
pub use recovery::{preview_recovery, AttemptRecovery, ResetReason};
pub use runner::{RecoveryDecision, WorkflowObservation, WorkflowRunner};
pub use types::{
    CleanupCause, NodeExecutionRequest, NodeExecutionResult, NodeProgressReporter,
    NodeProgressUpdate, RuntimeError, RuntimeEvent, RuntimeSecurity, WorkflowActivitySnapshot,
    WorkflowExecutionFuture, WorkflowNodeExecutor,
};

#[cfg(test)]
#[path = "workflow_runtime_tests.rs"]
mod tests;

#[cfg(any(test, feature = "test-support"))]
#[path = "workflow_runtime_test_support.rs"]
pub mod test_support;

#[cfg(test)]
#[path = "workflow_runtime_recovery_tests.rs"]
mod recovery_tests;
