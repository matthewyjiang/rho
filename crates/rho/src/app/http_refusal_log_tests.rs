use pretty_assertions::assert_eq;
use tokio::time::Instant;

use super::{Logged, RefusalLog, ServerLog, REFUSALS_LOGGED, WINDOW};

// Covers: a flood of refused pairings logs at most REFUSALS_LOGGED lines a
// window plus one naming the limit, and the next window logs again,
// first saying how many it left out, so a flood neither fills the log nor
// vanishes from it.
// Owner: http_refusal_log (pure).
#[test]
fn a_flood_of_refusals_logs_a_window_s_worth_and_counts_the_rest() {
    let log = RefusalLog::new(ServerLog::Stderr("rho daemon serve"), "refused pairings");
    let start = Instant::now();
    let flood: Vec<Logged> = (0..REFUSALS_LOGGED + 3).map(|_| log.admit(start)).collect();
    let mut expected: Vec<Logged> = (0..REFUSALS_LOGGED)
        .map(|_| Logged::Yes { left_out: 0 })
        .collect();
    expected.extend([Logged::LimitReached, Logged::LeftOut, Logged::LeftOut]);
    assert_eq!(flood, expected);

    let last_moment = start + WINDOW - std::time::Duration::from_millis(1);
    assert_eq!(log.admit(last_moment), Logged::LeftOut);
    assert_eq!(
        [log.admit(start + WINDOW), log.admit(start + WINDOW * 3)],
        [Logged::Yes { left_out: 4 }, Logged::Yes { left_out: 0 }]
    );
}
