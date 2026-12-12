use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

// Covers: observed rows retain their age and can have no percentage; the
// last probe removes older plan-only windows. Unknown text isn't safe wire copy.
// Owner: conversion from Claude observations to a limits sample.
#[test]
fn observed_windows_keep_their_ages_and_only_known_labels() {
    let mut state = RateLimitState::default();
    for (at, info) in [
        (
            990,
            json!({"rateLimitType":"seven_day_fable", "utilization":0.1}),
        ),
        (
            1000,
            json!({"rateLimitType":"five_hour", "status":"allowed_warning", "utilization":0.25}),
        ),
        (
            1010,
            json!({"rateLimitType":"private-key", "status":"private-status", "isUsingOverage":true}),
        ),
    ] {
        state.merge_window(rate_limit::RateLimitObservation::with_order(
            serde_json::from_value(info).unwrap(),
            at * 1_000_000_000,
            1,
            "test",
        ));
    }
    state.last_probe_unix = Some(1_000);
    let live = claude_sample(&state, 1_015).unwrap();
    assert_eq!(live.origin, LimitsOrigin::Live);
    let stale = claude_sample(&state, 1_600).unwrap();
    let mut warning = LimitsWindow::new("5-hour".into());
    warning.remaining_percent = Some(75.0);
    warning.note = Some("warning".into());
    warning.observed_at_unix = Some(1_000);
    let mut other = LimitsWindow::new("Window 2".into());
    other.note = Some("using overage".into());
    other.observed_at_unix = Some(1_010);
    assert_eq!(
        stale,
        LimitsSample::new(LimitsOrigin::Observed, 1_000, vec![warning, other])
    );
}
