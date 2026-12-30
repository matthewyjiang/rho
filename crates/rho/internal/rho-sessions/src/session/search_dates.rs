//! The dates a search is limited to, in the machine's own time zone, which
//! is what a person means by a day, and how an excerpt shows its own.

use chrono::{
    DateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat, TimeDelta, TimeZone,
};
use serde::Deserialize;

/// How an excerpt shows when its message was saved. [`Date`] reads it back.
const SHOWN: &str = "%Y-%m-%d %H:%M";

/// A date as an agent writes it: a stretch of time, as long as it is exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum Date {
    /// A whole day.
    Day(NaiveDate),
    /// A whole minute, as [`SHOWN`].
    Minute(NaiveDateTime),
    /// A second, in unix seconds.
    Second(i64),
}

#[derive(Debug, thiserror::Error)]
#[error("`{0}` is not a date: write a day as 2026-12-20, or a time as 2026-12-20 17:22 or 2026-12-20T17:22:00+01:00")]
pub struct NotADate(String);

impl TryFrom<String> for Date {
    type Error = NotADate;

    fn try_from(text: String) -> Result<Self, NotADate> {
        let date = text.trim();
        // chrono reads `26-12-20` as a day in the year 26, which would limit
        // nothing.
        let is_recent = |day: NaiveDate| day.year() >= 1970;
        if let Some(day) = date.parse().ok().filter(|day| is_recent(*day)) {
            return Ok(Self::Day(day));
        }
        let time = NaiveDateTime::parse_from_str(&date.replacen('T', " ", 1), SHOWN);
        if let Some(time) = time.ok().filter(|time| is_recent(time.date())) {
            return Ok(Self::Minute(time));
        }
        DateTime::parse_from_rfc3339(date)
            .map(|time| Self::Second(time.timestamp()))
            .map_err(|_| NotADate(text))
    }
}

impl Date {
    /// Its first second and the first one after it, in unix seconds. A minute
    /// that clocks went back over is all from its first time to its second,
    /// since a shown time doesn't say which it is.
    fn span<Z: TimeZone>(self, zone: &Z) -> (i64, i64) {
        let midnight = |day: NaiveDate| instants(day.and_time(NaiveTime::MIN), zone).0;
        match self {
            Self::Day(day) => (midnight(day), day.succ_opt().map_or(i64::MAX, midnight)),
            Self::Minute(time) => {
                let (first, last) = instants(time, zone);
                (first, last.saturating_add(60))
            }
            Self::Second(second) => (second, second.saturating_add(1)),
        }
    }
}

/// The first and the last unix second at which `zone` shows `time`: two when
/// clocks went back over it, and the first after the gap when they skipped
/// it. The order `LocalResult` has the two in differs by platform.
fn instants<Z: TimeZone>(time: NaiveDateTime, zone: &Z) -> (i64, i64) {
    // Zones change on whole minutes, and the longest gap was a day.
    (0..=24 * 60)
        .filter_map(|minutes| time.checked_add_signed(TimeDelta::minutes(minutes)))
        .find_map(|time| {
            let found = zone.from_local_datetime(&time);
            // The moment clocks go back counts as ambiguous too, though they
            // never show the time it would have been.
            let shows = |at: &DateTime<Z>| {
                let at = zone.timestamp_opt(at.timestamp(), 0).single();
                at.is_some_and(|at| at.naive_local() == time)
            };
            let found = [found.clone().earliest(), found.latest()];
            let found = found.into_iter().flatten().filter(shows);
            let found = found.map(|at| at.timestamp());
            Some((found.clone().min()?, found.max()?))
        })
        // No zone leaves out more; a time chrono can't place is past any
        // message's.
        .unwrap_or_else(|| {
            let utc = time.and_utc().timestamp();
            (utc, utc)
        })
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

    /// Its `since` and `until` as exact times, which mean the same on a
    /// machine in another time zone; `None` for an end it leaves open.
    pub fn exact(self) -> [Option<String>; 2] {
        let since = (self.from != i64::MIN).then_some(self.from);
        let until = (self.before != i64::MAX).then(|| self.before - 1);
        [since, until].map(|end| end.and_then(exact_time))
    }

    /// SQL that holds for a row of a table `evidence` saved in this period. A message whose
    /// time is unknown counts, and its excerpt shows none: left out, it would
    /// read as "never said".
    pub fn sql(self) -> String {
        let Self { from, before } = self;
        format!(
            "(evidence.saved_at is null
              or (evidence.saved_at>={from} and evidence.saved_at<{before}))"
        )
    }
}

/// Unix second `at` for another machine, whose time zone may differ.
/// [`Date`] and [`show_exact`] read it back. `None` outside the years 0 to
/// 9999, which RFC 3339 can't write; no message is from there, so an end of a
/// [`Period`] there is as good as open.
pub(super) fn exact_time(at: i64) -> Option<String> {
    let time = DateTime::from_timestamp(at, 0).filter(|time| (0..=9999).contains(&time.year()))?;
    Some(time.to_rfc3339_opts(SecondsFormat::Secs, /*use_z*/ true))
}

/// An [`exact_time`] as [`show_time`] shows it here.
pub(super) fn show_exact<Z: TimeZone>(time: &str, zone: &Z) -> Option<String>
where
    Z::Offset: std::fmt::Display,
{
    let time = DateTime::parse_from_rfc3339(time).ok()?;
    show_time(time.timestamp(), zone)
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
