//! When a trigger is due. Times are compared with the wall clock, in unix
//! seconds, each time the daemon looks, so a machine that slept or whose
//! clock was set needs no special case: a time missed meanwhile, however
//! often, is due once.

use std::time::Duration;

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone};
use serde::{Deserialize, Serialize};

const DAY: u64 = 24 * 60 * 60;

/// When a trigger runs by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Schedule {
    Every(Duration),
    Once {
        at: u64,
        every: Option<Duration>,
    },
    /// Once a day at this local time.
    Daily(NaiveTime),
}

/// Where a trigger stands on its schedule: the unix second it is next due
/// after. Set when the trigger is added, changed or resumed, and moved on
/// by each run the schedule starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct Since(u64);

/// What [`Since::look`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look {
    /// Since this unix second: the last time it was, when it missed several.
    Due(u64),
    /// Not before this unix second, as the clock stands now.
    At(u64),
}

impl Since {
    pub(super) fn new(now: u64) -> Self {
        Self(now)
    }

    /// Whether `schedule` is due at `now`, by the local time of `zone`, and
    /// moved on past this run if so.
    ///
    /// A clock set back never leaves a trigger waiting much longer than its
    /// schedule says, and one set back by less than a day does not repeat a
    /// daily run.
    pub(super) fn look<Z: TimeZone>(&mut self, schedule: Schedule, now: u64, zone: &Z) -> Look {
        match schedule {
            Schedule::Once { at, every } => {
                if let Some(every) = every.filter(|_| self.0 >= at) {
                    return self.look(Schedule::Every(every), now, zone);
                }
                if at > now {
                    return Look::At(at);
                }
                self.0 = now;
                Look::Due(at)
            }
            Schedule::Every(every) => {
                self.0 = self.0.min(now);
                let next = self.0.saturating_add(every.as_secs());
                if next > now {
                    return Look::At(next);
                }
                let due = now - (now - next) % every.as_secs().max(1);
                // Late by less than a period, the next run keeps its place,
                // so runs do not drift; after a longer gap it counts from now.
                self.0 = match next.saturating_add(every.as_secs()) > now {
                    true => next,
                    false => now,
                };
                Look::Due(due)
            }
            Schedule::Daily(at) => {
                let after = |since| daily_after(at, since, zone).unwrap_or(u64::MAX);
                let next = after(self.0);
                if next <= now {
                    let mut due = next;
                    // Two days hold the last time, however many were missed.
                    let mut later = after(next.max(now.saturating_sub(2 * DAY)));
                    while later <= now {
                        due = later;
                        later = after(later);
                    }
                    self.0 = now;
                    return Look::Due(due);
                }
                let coming = after(now);
                // At most today's run, which ran before the clock was set
                // back, is skipped.
                if next > after(coming) {
                    self.0 = now;
                    return Look::At(coming);
                }
                Look::At(next)
            }
        }
    }
}

/// The first unix second after `since` at which it is `at` in `zone`. A day
/// whose clock skips `at` has it right after the gap, and one whose clock
/// shows it twice has it the first time only. `None` past the dates chrono
/// knows.
fn daily_after<Z: TimeZone>(at: NaiveTime, since: u64, zone: &Z) -> Option<u64> {
    let since = i64::try_from(since).ok()?;
    let day: NaiveDate = DateTime::from_timestamp(since, 0)?
        .with_timezone(zone)
        .date_naive();
    // From the day before: a gap over midnight moves its time into this one.
    day.pred_opt()?
        .iter_days()
        .take(5)
        .filter_map(|day| first_instant(day.and_time(at), zone))
        .find(|instant| *instant > since)
        .and_then(|instant| u64::try_from(instant).ok())
}

/// The first unix second at which `zone` shows `local`, or the first after
/// the gap that skips it. Zones change on whole minutes, and the longest
/// gap was a day, when a country moved across the date line.
fn first_instant<Z: TimeZone>(local: NaiveDateTime, zone: &Z) -> Option<i64> {
    const LONGEST_GAP_MINUTES: i64 = 24 * 60;
    (0..=LONGEST_GAP_MINUTES).find_map(|minutes| {
        let local = local.checked_add_signed(TimeDelta::minutes(minutes))?;
        let found = zone.from_local_datetime(&local);
        // `chrono::Local` names the later of two first, and at the end of the
        // hour that comes twice also one that shows another time.
        [found.clone().earliest()?, found.latest()?]
            .into_iter()
            .filter(|at| zone.from_utc_datetime(&at.naive_utc()).naive_local() == local)
            .map(|at| at.timestamp())
            .min()
    })
}

#[cfg(test)]
#[path = "due_tests.rs"]
mod tests;
