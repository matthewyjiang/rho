use std::time::Duration;

use pretty_assertions::assert_eq;

use super::retry_delay;

// Covers: waits double to one cap, which also bounds the provider's
// Retry-After; a hint never shortens the doubling wait, and no failure count
// overflows it.
// Owner: sdk retry policy
#[test]
fn waits_double_up_to_the_cap_and_honor_longer_hints() {
    let secs = Duration::from_secs;
    let waits = [
        (1, None, secs(1)),
        (2, None, secs(2)),
        (9, None, secs(256)),
        (10, None, secs(300)),
        (u32::MAX, None, secs(300)),
        (1, Some(Duration::ZERO), secs(1)),
        (1, Some(secs(90)), secs(90)),
        (6, Some(secs(3)), secs(32)),
        (1, Some(secs(7200)), secs(300)),
    ];
    assert_eq!(
        waits.map(|(failures, hint, _)| (failures, hint, retry_delay(failures, hint))),
        waits
    );
}
