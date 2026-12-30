use chrono::{FixedOffset, LocalResult};
use pretty_assertions::assert_eq;

use super::*;

fn date(text: &str) -> Result<Date, NotADate> {
    Date::try_from(text.to_owned())
}

// Covers: a limit must cover the whole day, minute or second it names, in the
// machine's zone unless it names one, and take the time an excerpt shows, or
// a message at its edge is missed. Anything else is refused.
// Owner: session search dates.
#[test]
fn a_date_covers_all_it_names_in_the_machines_zone() {
    let zone = FixedOffset::west_opt(8 * 3600).unwrap();
    // 2026-12-20 00:00 at UTC-8.
    let day = 1_797_753_600;
    for (text, expected) in [
        ("2026-12-20", Some((day, day + 86_400))),
        ("2026-12-20 17:22", Some((day + 62_520, day + 62_580))),
        ("2026-12-20T17:22", Some((day + 62_520, day + 62_580))),
        (
            "2026-12-20T17:22:05-08:00",
            Some((day + 62_525, day + 62_526)),
        ),
        ("2026-12-20T08:00:00Z", Some((day, day + 1))),
        ("2026-13-20", None),
        ("20.12.2026", None),
        ("26-12-20", None),
        ("26-12-20 17:22", None),
        ("yesterday", None),
    ] {
        assert_eq!(
            date(text).ok().map(|date| date.span(&zone)),
            expected,
            "{text}"
        );
    }
    let seen = show_time(day + 62_525, &zone).unwrap();
    assert_eq!(
        date(&seen).unwrap().span(&zone),
        (day + 62_520, day + 62_580)
    );
    let since_after_until = Period::new(date("2026-12-21").ok(), date("2026-12-20").ok(), &zone);
    assert!(since_after_until.is_err());
}

// Covers: a day asked of a machine in another time zone becomes that
// machine's day, or an excerpt's time comes back in its zone.
// Owner: session search dates.
#[test]
fn a_period_means_the_same_in_another_zone() {
    let [here, there] = [-8, 9].map(|hours| FixedOffset::east_opt(hours * 3600).unwrap());
    let day = date("2026-12-20").ok();
    for (since, until) in [(day, day), (day, None), (None, day), (None, None)] {
        let period = Period::new(since, until, &here).unwrap();
        let [since, until] = period.map_or([None, None], Period::exact);
        let [since, until] = [since, until].map(|end| end.map(|end| date(&end).unwrap()));
        assert_eq!(Period::new(since, until, &there).unwrap(), period);
    }
    let last = Period::new(day, date("9999-12-31").ok(), &here).unwrap();
    let [since, until] = last.unwrap().exact();
    assert_eq!((since.is_some(), until), (true, None));
    let sent = exact_time(1_797_753_600).unwrap();
    assert_eq!(
        show_exact(&sent, &here).as_deref(),
        Some("2026-12-20 00:00")
    );
}

/// UTC until `at`, in unix seconds, and an hour behind it from then on, so
/// the hour before `at` shows twice. Names the later of two times first, and
/// takes the moment of the change for ambiguous, as chrono does on Unix.
#[derive(Clone, Copy)]
struct BackAt(i64);

impl TimeZone for BackAt {
    type Offset = FixedOffset;

    fn from_offset(_: &FixedOffset) -> Self {
        Self(i64::MAX)
    }

    fn offset_from_local_date(&self, day: &NaiveDate) -> LocalResult<FixedOffset> {
        self.offset_from_local_datetime(&day.and_time(NaiveTime::MIN))
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<FixedOffset> {
        let [before, after] = [0, 1].map(|hours| FixedOffset::west_opt(hours * 3600).unwrap());
        let local = local.and_utc().timestamp();
        if local < self.0 - 3600 {
            LocalResult::Single(before)
        } else if local <= self.0 {
            LocalResult::Ambiguous(after, before)
        } else {
            LocalResult::Single(after)
        }
    }

    fn offset_from_utc_date(&self, day: &NaiveDate) -> FixedOffset {
        self.offset_from_utc_datetime(&day.and_time(NaiveTime::MIN))
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
        let hours = i32::from(utc.and_utc().timestamp() >= self.0);
        FixedOffset::west_opt(hours * 3600).unwrap()
    }
}

// Covers: when clocks go back, a shown time names two minutes and must find
// the messages of both, and a day must hold every message shown with it, or
// a limit misses an hour of messages without a word.
// Owner: session search dates.
#[test]
fn a_date_covers_an_hour_that_comes_twice() {
    // 2026-12-20 00:00 UTC.
    let day = 1_797_724_800;
    // At 02:00, at 01:00, so that midnight comes twice, and at midnight, so
    // that the day before gets an hour longer.
    for (change, starts) in [(day + 7200, day), (day + 3600, day), (day, day + 3600)] {
        let zone = BackAt(change);
        let next_day = day + 86_400 + 3600;
        let span = |text: &str| date(text).unwrap().span(&zone);
        assert_eq!(span("2026-12-20"), (starts, next_day), "{change}");
        assert_eq!(span("2026-12-19").1, starts, "{change}");
        for saved_at in [change - 1800, change + 1800] {
            let (from, before) = span(&show_time(saved_at, &zone).unwrap());
            assert!((from..before).contains(&saved_at), "{change} {saved_at}");
        }
    }
}
