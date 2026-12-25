//! The dates a search is limited to, in the machine's own time zone, which
//! is what a person means by a day, and how an excerpt shows its own.

use chrono::{DateTime, Days, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone};
use serde::Deserialize;

/// How an excerpt shows when its message was saved. [`Date`] reads it back.
const SHOWN: &str = "%Y-%m-%d %H:%M";

/// A date as an agent writes it: a stretch of time, as long as it is exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub(crate) enum Date {
    /// A whole day.
    Day(NaiveDate),
    /// A whole minute, as [`SHOWN`].
    Minute(NaiveDateTime),
    /// A second, in unix seconds.
    Second(i64),
}

#[derive(Debug, thiserror::Error)]
#[error("`{0}` is not a date: write a day as 2026-12-20, or a time as 2026-12-20 17:22 or 2026-12-20T17:22:00+01:00")]
pub(crate) struct NotADate(String);

impl TryFrom<String> for Date {
    type Error = NotADate;

    fn try_from(text: String) -> Result<Self, NotADate> {
        let date = text.trim();
        if let Ok(day) = date.parse() {
            return Ok(Self::Day(day));
        }
        if let Ok(time) = NaiveDateTime::parse_from_str(&date.replacen('T', " ", 1), SHOWN) {
            return Ok(Self::Minute(time));
        }
        DateTime::parse_from_rfc3339(date)
            .map(|time| Self::Second(time.timestamp()))
            .map_err(|_| NotADate(text))
    }
}

impl Date {
    /// Its first second and the first one after it, in unix seconds.
    fn span<Z: TimeZone>(self, zone: &Z) -> (i64, i64) {
        let of = |from: NaiveDateTime, to: Option<NaiveDateTime>| {
            let start = first_second(from, zone);
            (start, to.map_or(i64::MAX, |to| first_second(to, zone)))
        };
        match self {
            Self::Day(day) => of(
                day.and_time(NaiveTime::MIN),
                day.checked_add_days(Days::new(1))
                    .map(|next| next.and_time(NaiveTime::MIN)),
            ),
            Self::Minute(time) => {
                let (start, _) = of(time, None);
                (start, start.saturating_add(60))
            }
            Self::Second(second) => (second, second.saturating_add(1)),
        }
    }
}

/// The unix second `time` is in `zone`: the earlier one when clocks went back
/// over it, and the first after the gap when they skipped it.
fn first_second<Z: TimeZone>(time: NaiveDateTime, zone: &Z) -> i64 {
    // Clocks skip a few hours at most; a day a zone left out is 24.
    (0..=24 * 4)
        .filter_map(|quarters| time.checked_add_signed(TimeDelta::minutes(15 * quarters)))
        .find_map(|time| zone.from_local_datetime(&time).earliest())
        .map_or_else(|| time.and_utc().timestamp(), |time| time.timestamp())
}

/// The unix seconds a search is limited to: from `from` to before `before`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Period {
    from: i64,
    before: i64,
}

impl Period {
    /// From the start of `since` to the end of `until`; `None` without
    /// either.
    pub fn new<Z: TimeZone>(
        since: Option<Date>,
        until: Option<Date>,
        zone: &Z,
    ) -> anyhow::Result<Option<Self>> {
        if since.is_none() && until.is_none() {
            return Ok(None);
        }
        let period = Self {
            from: since.map_or(i64::MIN, |date| date.span(zone).0),
            before: until.map_or(i64::MAX, |date| date.span(zone).1),
        };
        anyhow::ensure!(
            period.from < period.before,
            "sessions search dates: `since` is after `until`"
        );
        Ok(Some(period))
    }

    /// SQL that holds for evidence `e` saved in this period. A message whose
    /// time is unknown counts, and its excerpt shows none: left out, it would
    /// read as "never said".
    pub fn sql(self) -> String {
        let Self { from, before } = self;
        format!("(e.saved_at is null or (e.saved_at>={from} and e.saved_at<{before}))")
    }
}

/// When a message saved at unix second `saved_at` was, for its excerpt.
pub(super) fn show_time<Z: TimeZone>(saved_at: i64, zone: &Z) -> Option<String>
where
    Z::Offset: std::fmt::Display,
{
    let time = zone.timestamp_opt(saved_at, 0).single()?;
    Some(time.format(SHOWN).to_string())
}

#[cfg(test)]
#[path = "search_dates_tests.rs"]
mod tests;
