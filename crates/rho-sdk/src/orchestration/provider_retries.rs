//! The retry budget of one model request or one compaction.

use std::time::Duration;

use super::retry_delay::retry_delay;
use crate::{ProviderError, RunEvent};

/// Counts retries against [`crate::RhoBuilder::provider_max_retries`].
pub(super) struct ProviderRetries {
    max: u32,
    made: u32,
    /// Failures alone lengthen the wait; malformed responses do not.
    failures: u32,
}

impl ProviderRetries {
    pub(super) fn new(max: u32) -> Self {
        Self {
            max,
            made: 0,
            failures: 0,
        }
    }

    pub(super) fn exhausted(&self) -> bool {
        self.made == self.max
    }

    /// Takes one retry, or returns `false` when none is left.
    pub(super) fn take(&mut self) -> bool {
        let left = self.made < self.max;
        self.made += u32::from(left);
        left
    }

    /// Takes the retry that follows `error` and returns how long to wait
    /// before it, or `None` when `error` is permanent or no retry is left.
    pub(super) fn take_after(&mut self, error: &ProviderError) -> Option<Duration> {
        if !error.is_retryable() || !self.take() {
            return None;
        }
        self.failures += 1;
        Some(retry_delay(self.failures, error.retry_after()))
    }

    /// Tells hosts the run waits `wait` before the retry just taken.
    pub(super) fn scheduled(&self, wait: Duration) -> RunEvent {
        RunEvent::ProviderRetryScheduled {
            retry: self.made,
            max_retries: self.max,
            wait,
        }
    }

    /// Names the retry just taken and why it is needed.
    pub(super) fn describe(&self, cause: &str) -> String {
        format!("provider retry {} of {}: {cause}", self.made, self.max)
    }
}
