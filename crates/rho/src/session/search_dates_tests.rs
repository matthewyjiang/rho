use chrono::FixedOffset;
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
