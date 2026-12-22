//! What a person reads while a turn waits to ask its provider again.

use std::time::Duration;

use rho_sdk::RunEvent;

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

/// [`waiting`], when `event` starts a wait long enough to look like a hang.
pub(crate) fn long_wait_notice(event: &RunEvent) -> Option<String> {
    match event {
        RunEvent::ProviderRetryScheduled {
            retry,
            max_retries,
            wait,
        } if *wait > LONGEST_QUIET_WAIT => Some(waiting(*retry, *max_retries, *wait)),
        _ => None,
    }
}
