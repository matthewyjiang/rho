//! How many triggers a machine keeps, and how often one may run. Both stop
//! an agent from multiplying its own work without anyone noticing.

use serde::{Deserialize, Serialize};

/// The most triggers on a machine.
pub(super) const TRIGGERS: usize = 25;

/// The shortest time between two runs of a trigger, in seconds.
pub(super) const SHORTEST_EVERY: u64 = 60;

/// The most runs of one trigger in 24 hours: twice what an hourly one needs.
/// As many turns has a channel of the bot.
pub(crate) const RUNS_A_DAY: usize = 50;

const DAY: u64 = 24 * 60 * 60;

/// A limit reached, and what would lift it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum LimitReached {
    #[error("this machine has {TRIGGERS} triggers, its limit; remove one first")]
    Triggers,
    #[error("it ran {RUNS_A_DAY} times in the last 24 hours, the limit for one trigger")]
    Runs {
        /// The unix second from which it may run again.
        until: u64,
    },
}

/// Whether a machine with `count` triggers may have one more.
pub(super) fn admit_trigger(count: usize) -> Result<(), LimitReached> {
    match count < TRIGGERS {
        true => Ok(()),
        false => Err(LimitReached::Triggers),
    }
}

/// When a trigger ran in the last 24 hours, in unix seconds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct RecentRuns(Vec<u64>);

impl RecentRuns {
    /// Whether the trigger may run at `now`.
    pub(crate) fn admit(&self, now: u64) -> Result<(), LimitReached> {
        let mut recent: Vec<u64> = self.recent(now).collect();
        recent.sort_unstable();
        match recent.len().checked_sub(RUNS_A_DAY) {
            None => Ok(()),
            // Once this one is a day old, fewer than the limit are left.
            Some(over) => Err(LimitReached::Runs {
                until: recent[over] + DAY,
            }),
        }
    }

    /// Counts a run at `now`.
    pub(crate) fn record(&mut self, now: u64) {
        self.0 = self.recent(now).chain([now]).collect();
    }

    /// The runs within a day of `now`, on either side: one far ahead was
    /// counted by a clock since set back, and would block the trigger until
    /// then.
    fn recent(&self, now: u64) -> impl Iterator<Item = u64> + '_ {
        self.0
            .iter()
            .copied()
            .filter(move |run| run.abs_diff(now) < DAY)
    }
}

#[cfg(test)]
#[path = "limits_tests.rs"]
mod tests;
