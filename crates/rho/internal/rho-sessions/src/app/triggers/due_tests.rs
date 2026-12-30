use std::time::Duration;

use chrono::{FixedOffset, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use pretty_assertions::assert_eq;

use super::{Look, Schedule, Since};

/// A zone whose clock changes once, from offset `before` to `after`.
#[derive(Clone)]
struct Changing {
    /// The change, in UTC.
    at: NaiveDateTime,
    before: FixedOffset,
    after: FixedOffset,
}

impl TimeZone for Changing {
    type Offset = FixedOffset;

    fn from_offset(offset: &FixedOffset) -> Self {
        Self {
            at: NaiveDateTime::MIN,
            before: *offset,
            after: *offset,
        }
    }

    fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<FixedOffset> {
        self.offset_from_local_datetime(&local.and_time(NaiveTime::MIN))
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<FixedOffset> {
        let before = *local - self.before;
        let after = *local - self.after >= self.at;
        // As `chrono::Local` has it on Unix: the later one first, and the end
        // of the hour that comes twice as one that does too.
        let before = before < self.at || (after && before == self.at);
        match (before, after) {
            (true, true) => LocalResult::Ambiguous(self.after, self.before),
            (true, false) => LocalResult::Single(self.before),
            (false, true) => LocalResult::Single(self.after),
            (false, false) => LocalResult::None,
        }
    }

    fn offset_from_utc_date(&self, utc: &NaiveDate) -> FixedOffset {
        self.offset_from_utc_datetime(&utc.and_time(NaiveTime::MIN))
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
        match *utc < self.at {
            true => self.before,
            false => self.after,
        }
    }
}

fn utc(text: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap()
}

/// `text`, a UTC time, in unix seconds.
fn unix(text: &str) -> u64 {
    utc(text).and_utc().timestamp().try_into().unwrap()
}

fn zone(change: &str, before: i32, after: i32) -> Changing {
    let hours = |hours: i32| FixedOffset::east_opt(hours * 3600).unwrap();
    Changing {
        at: utc(change),
        before: hours(before),
        after: hours(after),
    }
}

fn due(text: &str) -> Look {
    Look::Due(unix(text))
}

fn at(text: &str) -> Look {
    Look::At(unix(text))
}

/// Looks at each time in turn, and compares what that finds.
#[track_caller]
fn assert_looks(schedule: Schedule, zone: &Changing, since: &str, looks: &[(&str, Look)]) {
    let mut place = Since::new(unix(since));
    for (now, expected) in looks {
        let found = place.look(schedule, unix(now), zone);
        assert_eq!(found, *expected, "{schedule:?} since {since}, at {now}");
    }
}

// Covers: a missed, drifting or set-back clock running a trigger twice or never
// Owner: pure unit
#[test]
fn an_interval_runs_once_however_the_clock_moves() {
    let hourly = Schedule::Every(Duration::from_secs(3600));
    let utc = zone("2000-01-01 00:00:00", 0, 0);
    let since = "2026-12-23 10:00:00";
    // A run a little late keeps the next one's place.
    assert_looks(
        hourly,
        &utc,
        since,
        &[
            ("2026-12-23 10:59:59", at("2026-12-23 11:00:00")),
            ("2026-12-23 11:00:20", due("2026-12-23 11:00:00")),
            ("2026-12-23 11:00:20", at("2026-12-23 12:00:00")),
        ],
    );
    // Asleep for a day: one run, due the last time, and the next a whole hour later.
    assert_looks(
        hourly,
        &utc,
        since,
        &[
            ("2026-12-24 10:30:00", due("2026-12-24 10:00:00")),
            ("2026-12-24 10:30:00", at("2026-12-24 11:30:00")),
        ],
    );
    // Set back by a year: never further away than an hour.
    assert_looks(
        hourly,
        &utc,
        since,
        &[
            ("2025-12-23 10:00:00", at("2025-12-23 11:00:00")),
            ("2025-12-23 11:00:00", due("2025-12-23 11:00:00")),
        ],
    );
}

// Covers: a daily time lost or doubled by daylight saving, sleep or a set clock
// Owner: pure unit
#[test]
fn a_daily_time_runs_once_a_day() {
    let daily = |hour, minute| Schedule::Daily(NaiveTime::from_hms_opt(hour, minute, 0).unwrap());
    let berlin_spring = zone("2026-03-29 01:00:00", 1, 2);
    let berlin_autumn = zone("2026-10-25 01:00:00", 2, 1);
    let samoa = zone("2011-12-30 10:00:00", -10, 14);

    // 09:00 is 08:00 UTC before the change and 07:00 after it.
    assert_looks(
        daily(9, 0),
        &berlin_spring,
        "2026-03-28 07:00:00",
        &[
            ("2026-03-28 07:30:00", at("2026-03-28 08:00:00")),
            ("2026-03-28 08:00:00", due("2026-03-28 08:00:00")),
            ("2026-03-28 08:00:00", at("2026-03-29 07:00:00")),
        ],
    );
    // 02:30 is skipped that night: it runs at 03:00, and at 02:30 the next.
    assert_looks(
        daily(2, 30),
        &berlin_spring,
        "2026-03-28 12:00:00",
        &[
            ("2026-03-29 00:59:59", at("2026-03-29 01:00:00")),
            ("2026-03-29 01:00:00", due("2026-03-29 01:00:00")),
            ("2026-03-29 01:00:00", at("2026-03-30 00:30:00")),
        ],
    );
    // 02:30 comes twice that night, and runs the first time.
    assert_looks(
        daily(2, 30),
        &berlin_autumn,
        "2026-10-24 12:00:00",
        &[
            ("2026-10-25 00:30:00", due("2026-10-25 00:30:00")),
            ("2026-10-25 01:30:00", at("2026-10-26 01:30:00")),
        ],
    );
    // 03:00 ends the hour that comes twice, and comes once.
    assert_looks(
        daily(3, 0),
        &berlin_autumn,
        "2026-10-24 12:00:00",
        &[("2026-10-24 12:00:00", at("2026-10-25 02:00:00"))],
    );
    // The whole of 2011-12-30 was skipped: it runs as the 31st begins.
    assert_looks(
        daily(9, 0),
        &samoa,
        "2011-12-29 20:00:00",
        &[("2011-12-29 21:00:00", at("2011-12-30 10:00:00"))],
    );
    // Off for three days: one run, due the last time.
    assert_looks(
        daily(9, 0),
        &berlin_autumn,
        "2026-10-01 07:00:00",
        &[
            ("2026-10-04 12:00:00", due("2026-10-04 07:00:00")),
            ("2026-10-04 12:00:00", at("2026-10-05 07:00:00")),
        ],
    );
    // Set back a little right after a run: not again today. Set back by a
    // year: the next 09:00 by the new clock.
    assert_looks(
        daily(9, 0),
        &berlin_autumn,
        "2026-10-01 07:00:00",
        &[
            ("2026-10-01 06:59:58", at("2026-10-02 07:00:00")),
            ("2025-10-01 06:59:58", at("2025-10-01 07:00:00")),
            ("2025-10-01 07:00:00", due("2025-10-01 07:00:00")),
        ],
    );
}
