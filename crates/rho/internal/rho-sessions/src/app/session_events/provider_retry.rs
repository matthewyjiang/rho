//! How a model request that is sent again shows on the wire.

use std::time::Duration;

use rho_protocol::{RetryReason, SessionEvent as WireEvent};
use rho_sdk::{ProviderErrorKind, ProviderStreamResetReason};

/// The retry that follows a stream reset for `reason`. `scheduled` is the
/// wait the run last announced: a failure's own, sent just before its reset.
/// No wait is scheduled for the others, so one left from a compaction isn't
/// theirs.
pub(super) fn provider_retry(
    reason: &ProviderStreamResetReason,
    scheduled: Option<Duration>,
) -> WireEvent {
    let (reason, wait) = match reason {
        ProviderStreamResetReason::RetryableFailure {
            kind: ProviderErrorKind::RateLimit,
            ..
        } => (RetryReason::RateLimit, scheduled),
        ProviderStreamResetReason::RetryableFailure { .. } => {
            (RetryReason::ProviderError, scheduled)
        }
        ProviderStreamResetReason::InvalidResponse => (RetryReason::InvalidResponse, None),
        ProviderStreamResetReason::ContextOverflow => (RetryReason::ContextOverflow, None),
        // `ProviderStreamResetReason` is non-exhaustive. A reason a newer
        // SDK adds is still the provider failing a request, and a client
        // that shows it so says no more than it knows.
        _ => (RetryReason::ProviderError, None),
    };
    WireEvent::ProviderRetry {
        reason,
        retry_after_ms: wait.map(|wait| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)),
    }
}
