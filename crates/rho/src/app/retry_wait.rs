//! What a person reads while a turn waits to ask its provider again.

use std::time::Duration;

/// The longest wait only the status line mentions. Retries once stopped
/// after waits of 1, 2 and 4 seconds, which nobody took for a hang; a longer
/// one also says so in the conversation.
const LONGEST_QUIET_WAIT: Duration = Duration::from_secs(4);

/// Which retry the turn is on and how long it waits first.
pub(crate) fn waiting(retry: u32, max_retries: u32, wait: Duration) -> String {
    format!(
        "provider request failed; retry {retry} of {max_retries} in {}",
        rho_sdk::format_retry_after(wait)
    )
}

/// [`waiting`], when `wait` is long enough to look like a hang.
pub(crate) fn long_wait_notice(retry: u32, max_retries: u32, wait: Duration) -> Option<String> {
    (wait > LONGEST_QUIET_WAIT).then(|| waiting(retry, max_retries, wait))
}
