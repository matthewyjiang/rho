//! How many triggers a machine keeps, and how often one may run. Both stop
//! an agent from multiplying its own work without anyone noticing.

use std::ops::RangeInclusive;

use rho_protocol::Trigger;
use serde::{Deserialize, Serialize};

/// The most triggers on a machine.
pub(super) const TRIGGERS: usize = 25;

/// The shortest time between two runs of a trigger, in seconds.
pub(super) const SHORTEST_EVERY: u64 = 60;

/// The most runs of one trigger in 24 hours, unless a person set another
/// limit for it: twice what an hourly one needs.
pub(super) const RUNS_A_DAY: u32 = 50;

/// The limits a person may set, up to a run at each [`SHORTEST_EVERY`].
pub(super) const MAY_RUN_A_DAY: RangeInclusive<u32> = 1..=(DAY / SHORTEST_EVERY) as u32;

pub(super) const DAY: u64 = 24 * 60 * 60;

/// A limit reached, and what would lift it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum LimitReached {
    #[error("this machine has {TRIGGERS} triggers, its limit; remove one first")]
    Triggers,
    #[error("it reached its limit of {limit} runs in 24 hours")]
    Runs {
        limit: u32,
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

/// The most `trigger` runs in 24 hours.
pub(super) fn runs_a_day(trigger: &Trigger) -> u32 {
    trigger.daily_limit.unwrap_or(RUNS_A_DAY)
}

/// When the runs of a trigger in the last 24 hours were due, or started for
/// one run by hand, in unix seconds. Not when a late one ran, which would
/// still hold the next one that is on time.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct RecentRuns(Vec<u64>);

impl RecentRuns {
    /// Whether one that may run `limit` times a day may at `now`.
    pub(super) fn admit(&self, now: u64, limit: u32) -> Result<(), LimitReached> {
        self.admit_beside(/*owed*/ 0, now, limit)
    }

    /// [`Self::admit`], beside `owed` runs that are to count too.
    pub(super) fn admit_beside(
        &self,
        owed: usize,
        now: u64,
        limit: u32,
    ) -> Result<(), LimitReached> {
        let mut recent: Vec<u64> = self.recent(now).chain((0..owed).map(|_| now)).collect();
        recent.sort_unstable();
        match recent.len().checked_sub(limit as usize) {
            None => Ok(()),
            // Once this one is a day old, fewer than the limit are left.
            Some(over) => Err(LimitReached::Runs {
                limit,
                until: recent[over] + DAY,
            }),
        }
    }

    /// Counts a run that was due `at`, seen at `now`.
    pub(super) fn record(&mut self, at: u64, now: u64) {
        self.0 = self.recent(now).chain([at]).collect();
    }

    /// The run counted last doesn't count.
    pub(super) fn take_back(&mut self) {
        self.0.pop();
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
