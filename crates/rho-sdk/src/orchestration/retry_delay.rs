use std::time::Duration;

/// Wait before the first retry; doubles per retry.
const BASE_DELAY: Duration = Duration::from_secs(1);
/// The longest wait before any one retry, whether doubled up to or asked for
/// by the provider's `Retry-After`, so a multi-hour quota reset cannot hold a
/// retry that long. The final error still carries the provider's full hint.
pub const MAX_PROVIDER_RETRY_DELAY: Duration = Duration::from_secs(5 * 60);

/// How long to wait after the turn's `failures`th failed request: the
/// doubling delay, or the provider's `retry_after` when that is longer.
pub(super) fn retry_delay(failures: u32, retry_after: Option<Duration>) -> Duration {
    let doubling = BASE_DELAY.saturating_mul(2u32.saturating_pow(failures.saturating_sub(1)));
    doubling
        .max(retry_after.unwrap_or_default())
        .min(MAX_PROVIDER_RETRY_DELAY)
}

#[cfg(test)]
#[path = "retry_delay_tests.rs"]
mod tests;
