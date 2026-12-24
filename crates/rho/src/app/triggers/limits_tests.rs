use pretty_assertions::assert_eq;

use super::{LimitReached, RecentRuns, DAY, RUNS_A_DAY};

const NOW: u64 = 1_800_000_000;

// Covers: a trigger that runs without end, or one blocked for good
// Owner: pure unit
#[test]
fn runs_are_limited_over_the_last_day() {
    let mut runs = RecentRuns::default();
    for run in 0..RUNS_A_DAY as u64 {
        assert_eq!(runs.admit(NOW + run), Ok(()), "run {run}");
        runs.record(NOW + run);
    }
    let until = NOW + DAY;
    let looks = [
        (NOW + 60, Err(LimitReached::Runs { until })),
        (until - 1, Err(LimitReached::Runs { until })),
        (until, Ok(())),
        // The clock was a year ahead as it ran, and is right again.
        (NOW - 365 * DAY, Ok(())),
    ];
    for (now, admitted) in looks {
        assert_eq!(runs.admit(now), admitted, "at {now}");
    }
}
