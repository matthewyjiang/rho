use pretty_assertions::assert_eq;

use super::{ran_at, time_of, when};

// Covers: a time read as another than the one written
// Owner: pure unit
#[test]
fn a_time_reads_back_as_it_was_written() {
    let cases = [
        ((None, None), Some("By hand")),
        ((Some("1h"), None), Some("Every hour")),
        ((Some("90m"), None), Some("Every 90 minutes")),
        ((Some("2 days"), None), Some("Every 2 days")),
        ((Some("1h 30s"), None), Some("Every 1h 30s")),
        ((None, Some("09:00")), Some("Every day at 09:00")),
        ((Some("hourly"), None), None),
        ((Some("1h"), Some("09:00")), None),
    ];
    for ((every, at), shown) in cases {
        let read = time_of(every, at, /*once*/ None)
            .ok()
            .map(|time| when(time.as_ref()));
        assert_eq!(read.as_deref(), shown, "{every:?} {at:?}");
    }
}

// Covers: a late run read as one on time, or a time of another day as today's
// Owner: pure unit
#[test]
fn a_late_run_shows_when_it_was_due() {
    // 2027-01-15 08:00 UTC.
    let at = 1_800_000_000;
    let (hour, day) = (60 * 60, 24 * 60 * 60);
    let cases = [
        (None, at, "08:00"),
        (None, at + day, "Jan 15 08:00"),
        (Some(at - hour), at, "08:00 · due 07:00"),
        (Some(at - day), at, "08:00 · due Jan 14 08:00"),
        (Some(at - hour), at + day, "Jan 15 08:00 · due 07:00"),
    ];
    for (due, now, shown) in cases {
        assert_eq!(ran_at(at, due, now, &chrono::Utc), shown);
    }
}
