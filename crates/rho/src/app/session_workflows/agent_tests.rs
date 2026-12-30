use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

struct NeverCompletingAgentExecutor {
    cancelled: AtomicBool,
}
impl AgentCleanupHandle for NeverCompletingAgentExecutor {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
    fn wait(&mut self) -> AgentCleanupFuture<'_> {
        Box::pin(std::future::pending())
    }
}

// Covers: a stuck agent must report uncertain cleanup with the original stop cause.
// Owner: workflow agent cancellation.
#[tokio::test(flavor = "current_thread")]
async fn stuck_agent_preserves_cleanup_cause() {
    for (reason, expected_cause) in [
        (AgentStopReason::Cancellation, CleanupCause::Cancellation),
        (AgentStopReason::Timeout, CleanupCause::Timeout),
    ] {
        let mut never_completes = NeverCompletingAgentExecutor {
            cancelled: AtomicBool::new(false),
        };
        let cleanup = stop_agent(&mut never_completes, reason, std::time::Duration::ZERO).await;
        assert!(
            matches!(cleanup, Err(RuntimeError::CleanupUncertain { cause }) if cause == expected_cause)
        );
        assert!(never_completes.cancelled.load(Ordering::SeqCst));
    }
}
