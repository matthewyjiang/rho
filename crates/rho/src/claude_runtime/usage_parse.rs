//! Parse Claude Code print-mode `/usage` text into rate-limit windows.
//!
//! Claude owns the credential; this only reads the text `claude -p /usage`
//! prints, one line per window:
//! `Current week (all models): 76% used · resets Dec 5, 10am (America/New_York)`.
//! Window keys match stream `rate_limit_event` types so `/limits` can merge a
//! live read with last-observed cache.

use super::{rate_limit::RateLimitState, window_kind::WindowKind};
use crate::cli_runtime::stream_effect::RateLimitInfo;

/// Parse print-mode `/usage` text. Returns `None` when no window with a used
/// percent could be read.
pub(crate) fn parse_usage_text(text: &str, now_unix: i64) -> Option<RateLimitState> {
    let mut state = RateLimitState::default();
    for line in text.lines() {
        if let Some(info) = parse_window_line(line, now_unix) {
            state.merge_window(super::rate_limit::RateLimitObservation::capture(info));
        }
    }
    (!state.is_empty()).then_some(state)
}

/// One window line: its header, then `N% used` and `resets ...` after it.
fn parse_window_line(line: &str, now_unix: i64) -> Option<RateLimitInfo> {
    let (key, rest) = window_header(line)?;
    let used_percent = parse_used_percent(rest)?;
    Some(RateLimitInfo {
        status: None,
        rate_limit_type: Some(key),
        resets_at: parse_resets_at(rest, now_unix),
        utilization: Some(used_percent / 100.0),
        overage_status: None,
        overage_resets_at: None,
        is_using_overage: None,
    })
}

/// The window key a line starts with, and the text after the header.
fn window_header(line: &str) -> Option<(String, &str)> {
    let line = line.trim();
    let lower = line.to_ascii_lowercase();
    let fixed = [
        ("current session", WindowKind::FiveHour),
        ("extra usage", WindowKind::ExtraUsage),
    ];
    for (header, kind) in fixed {
        if lower.starts_with(header) {
            return Some((kind.key().to_owned(), &line[header.len()..]));
        }
    }
    let inner_start = "current week (".len();
    if !lower.starts_with("current week (") {
        return None;
    }
    let inner_len = lower[inner_start..].find(')')?;
    let inner = &lower[inner_start..inner_start + inner_len];
    Some((
        WindowKind::from_week_inner(inner).key().to_owned(),
        &line[inner_start + inner_len + 1..],
    ))
}

fn parse_used_percent(line: &str) -> Option<f64> {
    let lower = line.to_ascii_lowercase();
    let idx = lower.find("% used").or_else(|| lower.find("%used"))?;
    let before = line[..idx].trim_end();
    let token = before.split_whitespace().last()?;
    let value: f64 = token.parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    Some(value.clamp(0.0, 100.0))
}

fn parse_resets_at(line: &str, now_unix: i64) -> Option<i64> {
    let lower = line.to_ascii_lowercase();
    if !lower.contains("reset") {
        return None;
    }
    if let Some(seconds) = parse_relative_seconds(&lower) {
        return Some(now_unix.saturating_add(seconds));
    }
    parse_local_clock(&lower, now_unix)
}

fn parse_relative_seconds(text: &str) -> Option<i64> {
    let start = text.find(" in ")?;
    let mut seconds = 0_i64;
    let mut saw_unit = false;
    for token in text[start + 4..].split(|ch: char| !ch.is_ascii_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        let (digits, unit) = split_trailing_unit(token)?;
        let value: i64 = digits.parse().ok()?;
        seconds = seconds.saturating_add(match unit {
            "d" => value.saturating_mul(86_400),
            "h" => value.saturating_mul(3_600),
            "m" => value.saturating_mul(60),
            "s" => value,
            _ => return None,
        });
        saw_unit = true;
    }
    saw_unit.then_some(seconds)
}

fn split_trailing_unit(token: &str) -> Option<(&str, &str)> {
    let split = token.find(|ch: char| ch.is_ascii_alphabetic())?;
    Some((&token[..split], &token[split..]))
}

/// Resolve "Resets 5:30am" / "Resets Sep 5, 8am" against the local clock.
///
/// Time zones match by construction: the `claude` child inherits our
/// environment and prints reset times in the process `TZ` (TUI panel on
/// 2.1.252; print mode on adapter 0.114.0 printed this machine's zone), the
/// same zone `chrono::Local` reads here. The trailing "(America/New_York)"
/// label is only touched by the month-anchored day parse, which requires a
/// month name and so never matches digits inside a tz label like "(UTC+10)". Known gap, deliberately unhandled: a reset
/// landing in a DST-ambiguous or skipped local hour makes `single()` return
/// `None`, dropping the countdown for that window rather than showing a time
/// that is wrong by an hour.
///
/// A dated line ("Resets Sep 5, 8am") pins the day-of-month: weekly windows
/// reset at most 7 days out, so the day alone identifies the date within the
/// next 8 days - no month arithmetic needed. Clock-only lines resolve to
/// today-or-tomorrow, the degenerate range of the same search. A named day
/// with no future candidate in range yields `None` (misparse or stale panel)
/// rather than a confidently wrong date.
fn parse_local_clock(text: &str, now_unix: i64) -> Option<i64> {
    use chrono::Datelike;

    let (hour, minute) = parse_12h_time(text)?;
    let now = chrono::DateTime::from_timestamp(now_unix, 0)?
        .with_timezone(&chrono::Local)
        .naive_local();
    let today = now.date();
    let naive_time = chrono::NaiveTime::from_hms_opt(hour, minute, 0)?;
    let day = parse_day_of_month(text);
    let range = if day.is_some() { 0..=8 } else { 0..=1 };
    range
        .map(|offset| today + chrono::TimeDelta::days(offset))
        .filter(|date| day.is_none_or(|day| date.day() == day))
        .map(|date| date.and_time(naive_time))
        .find(|candidate| *candidate > now)
        .and_then(local_timestamp)
}

fn local_timestamp(candidate: chrono::NaiveDateTime) -> Option<i64> {
    Some(
        candidate
            .and_local_timezone(chrono::Local)
            .single()?
            .timestamp(),
    )
}

/// Day-of-month anchored on a month name: the `5` in "resets sep 5, 8am".
///
/// The month token is an anchor only - its value is not validated against
/// the resolved date (the day alone pins the date; see [`parse_local_clock`]).
/// Anchoring is what keeps digits elsewhere on the line - clock times, tz
/// labels like "(utc+10)", dollar amounts - from being misread as a day.
fn parse_day_of_month(text: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let (index, month) = MONTHS
        .iter()
        .filter_map(|month| Some((text.find(month)?, month)))
        .min()?;
    let rest = text[index + month.len()..].trim_start();
    let digits = &rest[..rest
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(rest.len())];
    let day: u32 = digits.parse().ok()?;
    (1..=31).contains(&day).then_some(day)
}

fn parse_12h_time(text: &str) -> Option<(u32, u32)> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        let hour: u32 = text[start..index].parse().ok()?;
        let mut minute = 0;
        if index < bytes.len() && bytes[index] == b':' {
            index += 1;
            let min_start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            if index - min_start != 2 {
                continue;
            }
            minute = text[min_start..index].parse().ok()?;
        }
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let rest = text.get(index..)?;
        let meridiem = if rest.starts_with("am") {
            "am"
        } else if rest.starts_with("pm") {
            "pm"
        } else {
            continue;
        };
        if hour == 0 || hour > 12 || minute > 59 {
            return None;
        }
        let hour24 = match (hour, meridiem) {
            (12, "am") => 0,
            (12, "pm") => 12,
            (h, "pm") => h + 12,
            (h, _) => h,
        };
        return Some((hour24, minute));
    }
    None
}

#[cfg(test)]
#[path = "usage_parse_tests.rs"]
mod tests;
