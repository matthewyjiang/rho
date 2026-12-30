use pretty_assertions::assert_eq;

use super::{LimitReached, RecentRuns, DAY, RUNS_A_DAY};

const NOW: u64 = 1_800_000_000;

// Covers: a trigger that runs without end, or one blocked for good
// Owner: pure unit
#[test]
fn runs_are_limited_over_the_last_day() {
    let mut runs = RecentRuns::default();
    for run in 0..u64::from(RUNS_A_DAY) {
        assert_eq!(runs.admit(NOW + run, RUNS_A_DAY), Ok(()), "run {run}");
        runs.record(/*at*/ NOW + run, /*now*/ NOW + run);
    }
    let until = NOW + DAY;
    let held = |limit, until| Err(LimitReached::Runs { limit, until });
    // With a lower limit it waits for more of its runs to be a day old.
    let lower = until + u64::from(RUNS_A_DAY) - 10;
    let looks = [
        (NOW + 60, RUNS_A_DAY, held(RUNS_A_DAY, until)),
        (until - 1, RUNS_A_DAY, held(RUNS_A_DAY, until)),
        (until, RUNS_A_DAY, Ok(())),
        (until, 10, held(10, lower)),
        (lower, 10, Ok(())),
        // The clock was a year ahead as it ran, and is right again.
        (NOW - 365 * DAY, RUNS_A_DAY, Ok(())),
    ];
    for (now, limit, admitted) in looks {
        assert_eq!(runs.admit(now, limit), admitted, "at {now}");
    }
}
