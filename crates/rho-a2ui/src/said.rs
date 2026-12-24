//! What a value of an item says: finding it by path, its words, and its age.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::pointer::Pointer;

/// A path inside one item, such as `finding/cause`. `.` is the item itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ItemPath(Option<Pointer>);

impl ItemPath {
    /// Reads `path`. One that no pointer can hold finds nothing.
    pub(crate) fn parse(path: &str) -> Self {
        let path = if path == "." { "" } else { path };
        Self(Pointer::parse(path).ok())
    }

    /// The value here, unless it is absent, null or empty text.
    pub(crate) fn find<'v>(&self, item: &'v Value) -> Option<&'v Value> {
        let segments = self.0.as_ref()?.segments().iter();
        let mut at = item;
        for segment in segments {
            at = match at {
                Value::Object(members) => members.get(segment)?,
                Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        let empty = match at {
            Value::Null => true,
            Value::String(text) => text.trim().is_empty(),
            _ => false,
        };
        (!empty).then_some(at)
    }

    pub(crate) fn text(&self, item: &Value) -> Option<String> {
        self.find(item).map(said)
    }
}

/// The member `key` of `value` as text, unless it is absent or empty.
pub(crate) fn text(value: &Value, key: &str) -> Option<String> {
    match value.get(key)? {
        Value::String(text) => Some(plain(text)).filter(|text| !text.is_empty()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// A value as a person reads it: `Yes` and `No`, a list with commas, and
/// text on one line.
pub(crate) fn said(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(true) => "Yes".to_owned(),
        Value::Bool(false) => "No".to_owned(),
        Value::String(text) => plain(text),
        Value::Array(items) => items.iter().map(said).collect::<Vec<_>>().join(", "),
        Value::Number(_) | Value::Object(_) => value.to_string(),
    }
}

/// `text` on one line. Item text is anyone's, so a control character, which
/// a terminal may obey, never comes through.
pub(crate) fn plain(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// How long before `now` the RFC 3339 time `at` was, in a few letters: `8m`,
/// `3h`, `2d`, or `now` for less than a minute and for a time to come.
/// `None` when `at` is no time.
#[must_use]
pub fn age(at: &str, now: DateTime<Utc>) -> Option<String> {
    let minutes = (now - time(at)?).num_minutes();
    Some(if minutes <= 0 {
        "now".to_owned()
    } else {
        span(minutes)
    })
}

fn time(at: &str) -> Option<DateTime<Utc>> {
    Some(DateTime::parse_from_rfc3339(at).ok()?.with_timezone(&Utc))
}

fn span(minutes: i64) -> String {
    match minutes {
        ..=59 => format!("{minutes}m"),
        60..=1439 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}
