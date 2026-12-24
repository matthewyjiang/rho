use std::time::{Duration, SystemTime};

use tokio::{sync::watch, time::Instant};

/// Maximum duration of one persistent turn, including tool waits and retries.
/// OpenAI's beta accepts only `24h`.
pub const PERSISTENT_REASONING_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

/// Absolute cutoff plus a monotonic bound so moving the wall clock back cannot
/// grant more time. Persist only the absolute cutoff, never the opt-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersistentReasoningDeadline {
    cutoff: SystemTime,
    instant: Instant,
}

impl PersistentReasoningDeadline {
    pub(super) fn start() -> Self {
        Self::until(SystemTime::now() + PERSISTENT_REASONING_LIMIT)
    }

    fn until(cutoff: SystemTime) -> Self {
        let now = Instant::now();
        let cutoff = cutoff.min(SystemTime::now() + PERSISTENT_REASONING_LIMIT);
        Self {
            cutoff,
            instant: now + cutoff.duration_since(SystemTime::now()).unwrap_or_default(),
        }
    }

    /// Earliest known UTC cutoff, suitable for recovery checkpointing.
    pub fn cutoff(self) -> SystemTime {
        self.cutoff
    }

    /// Time left before the earlier of the wall and monotonic cutoffs.
    pub fn remaining(self) -> Duration {
        self.instant.saturating_duration_since(Instant::now()).min(
            self.cutoff
                .duration_since(SystemTime::now())
                .unwrap_or_default(),
        )
    }
}

/// Live deadline for one logical user turn. Give each attempt a clone via
/// [`super::ProviderTurnContext::with_persistent_reasoning`]. Providers can
/// shorten the cutoff while streaming; all clones observe the same limit.
#[derive(Debug, Clone)]
pub struct PersistentReasoningTurn(watch::Sender<PersistentReasoningDeadline>);

impl From<PersistentReasoningDeadline> for PersistentReasoningTurn {
    fn from(deadline: PersistentReasoningDeadline) -> Self {
        Self(watch::channel(deadline).0)
    }
}

impl PersistentReasoningTurn {
    /// Start once at new user input, not per provider request.
    pub fn start() -> Self {
        PersistentReasoningDeadline::start().into()
    }

    /// Resume an explicitly active turn with its saved earliest cutoff. Do not
    /// infer an active turn from replayable provider context.
    pub fn resume(cutoff: SystemTime) -> Self {
        PersistentReasoningDeadline::until(cutoff).into()
    }

    /// Snapshot for checkpointing and synchronous expiry checks.
    pub fn deadline(&self) -> PersistentReasoningDeadline {
        *self.0.borrow()
    }

    /// Apply a provider-reported absolute cutoff, never extending this turn.
    pub fn shorten_to(&self, cutoff: SystemTime) {
        self.0.send_if_modified(|deadline| {
            if cutoff >= deadline.cutoff {
                return false;
            }
            let candidate = PersistentReasoningDeadline::until(cutoff);
            deadline.cutoff = cutoff;
            deadline.instant = deadline.instant.min(candidate.instant);
            true
        });
    }

    /// Wait for expiry, including any earlier deadline learned mid-request.
    /// Hosts should also guard waits outside provider calls (tools, backoff,
    /// compaction) and require new user input once this resolves.
    pub async fn expired(&self) {
        let mut deadlines = self.0.subscribe();
        loop {
            let remaining = deadlines.borrow_and_update().remaining();
            if remaining.is_zero() {
                return;
            }
            tokio::select! {
                _ = tokio::time::sleep(remaining) => return,
                _ = deadlines.changed() => {}
            }
        }
    }
}
