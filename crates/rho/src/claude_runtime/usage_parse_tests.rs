use pretty_assertions::assert_eq;

use super::parse_usage_text;

const NOW: i64 = 1_700_000_000;

fn window_map(text: &str) -> Vec<(String, Option<f64>, bool)> {
    let state = parse_usage_text(text, NOW).expect("parsed");
    state
        .sorted_windows()
        .into_iter()
        .map(|window| {
            (
                window.info.window_key().to_owned(),
                window.info.utilization,
                window.info.resets_at.is_some(),
            )
        })
        .collect()
}

fn resets_at(text: &str, now_unix: i64) -> i64 {
    let state = parse_usage_text(text, now_unix).expect("parsed");
    state.sorted_windows()[0].info.resets_at.expect("resets_at")
}

// Covers: print-mode window lines map onto stream rate-limit keys with used%,
// and lines that are not windows (the subscription note) are skipped.
// Owner: pure unit
#[test]
fn print_lines_map_session_weeks_and_extra() {
    let text = "\
You are currently using your subscription to power your Claude Code usage

Current session: 1% used · resets in 3h
Current week (all models): 76% used · resets Nov 18, 10am (America/New_York)
Current week (Sonnet only): 0% used · resets in 2d
Current week (Fable): 33% used · resets in 2d
Extra usage: 15% used · $77.33 / $500.00 spent · resets in 14d
";
    assert_eq!(
        window_map(text),
        vec![
            ("five_hour".into(), Some(0.01), true),
            ("seven_day".into(), Some(0.76), true),
            ("seven_day_sonnet".into(), Some(0.0), true),
            ("seven_day_fable".into(), Some(0.33), true),
            ("extra_usage".into(), Some(0.15), true),
        ]
    );
}

#[test]
fn relative_reset_in_hours_and_minutes_becomes_unix() {
    assert_eq!(
        resets_at("Current session: 10% used · resets in 1h 30m", NOW),
        NOW + 5_400
    );
}

// Covers: "resets Sep 5, 8am" must land on that day, not today-or-tomorrow.
// Weekly resets are at most 7 days out, so the day-of-month pins the date.
// The month token is only an anchor for the day number - its value is not
// validated, so the literal "Sep" here pairs fine with a November NOW.
// Owner: pure unit
#[test]
fn dated_reset_lands_on_the_named_day() {
    use chrono::{Datelike, TimeZone, Timelike};

    let now = chrono::Local.timestamp_opt(NOW, 0).unwrap();
    let target = now + chrono::TimeDelta::days(4);
    let text = format!(
        "Current week (all models): 26% used · resets Sep {}, 8am (America/Los_Angeles)",
        target.day()
    );
    let resolved = chrono::Local
        .timestamp_opt(resets_at(&text, NOW), 0)
        .unwrap();
    assert_eq!(
        (resolved.day(), resolved.hour(), resolved.minute()),
        (target.day(), 8, 0)
    );
}

// Covers: a clock-only reset ("resets 5:30am") still resolves today-or-tomorrow
// and must not misread the hour as a day-of-month.
// Owner: pure unit
#[test]
fn clock_only_reset_stays_within_a_day() {
    let delta = resets_at(
        "Current session: 29% used · resets 5:30am (America/Los_Angeles)",
        NOW,
    ) - NOW;
    assert!((0..=86_400).contains(&delta), "{delta}");
}

// Covers: digits inside a tz label ("(UTC+10)", "(EST5EDT)") must not be read
// as a day-of-month and push a clock-only reset days into the future.
// Drive from early in the month so a misread 5 or 10 falls inside the nine-day
// search window (NOW is Nov 14, which excludes both).
// Owner: pure unit
#[test]
fn tz_label_digits_are_not_a_day_of_month() {
    const EARLY_IN_MONTH: i64 = 1_698_926_400; // 2023-11-02T12:00:00Z
    for label in ["(UTC+10)", "(EST5EDT)", "(GMT-5)"] {
        let text = format!("Current session: 29% used · resets 5:30am {label}");
        let delta = resets_at(&text, EARLY_IN_MONTH) - EARLY_IN_MONTH;
        assert!((0..=86_400).contains(&delta), "{label}: {delta}");
    }
}

// Covers: a window line without a used percent yields no window.
// Owner: pure unit
#[test]
fn window_without_percent_is_skipped() {
    assert!(parse_usage_text("Current session: resets in 1h", NOW).is_none());
}
