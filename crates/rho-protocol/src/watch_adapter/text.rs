//! Text in an answer: ids, which are refused when they are wrong, and what
//! other people wrote, which is cut.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use super::{LINE_MAX_CHARS, TEXT_MAX_CHARS};
use crate::forge_adapter::{plain_text, InvalidText};

plain_text!(
    /// An id: 1 to 256 characters, with no control characters. A number is
    /// written as a string.
    Id,
    1,
    256,
    "^[^\\u0000-\\u001f\\u007f-\\u009f]{1,256}$"
);

plain_text!(
    /// Where the adapter got to, in its own words: 1 to 65536 characters,
    /// with no control characters. rho gives it back and never reads it.
    #[schemars(extend("maxLength" = 65_536))]
    Cursor,
    1,
    65_536,
    "^[^\\u0000-\\u001f\\u007f-\\u009f]+$"
);

/// Reads text for one line.
pub(super) fn line<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    String::deserialize(deserializer).map(one_line)
}

/// Reads optional text for one line.
pub(super) fn optional_line<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::deserialize(deserializer).map(|text| text.map(one_line))
}

/// Reads a list of texts for one line each.
pub(super) fn lines<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let texts: Option<Vec<String>> = Option::deserialize(deserializer)?;
    Ok(texts
        .unwrap_or_default()
        .into_iter()
        .map(one_line)
        .collect())
}

/// Reads an item's `text`, which keeps its line breaks and tabs.
pub(super) fn optional_text<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let text: Option<String> = Option::deserialize(deserializer)?;
    let breaks = |c| matches!(c, '\n' | '\r' | '\t');
    Ok(text.map(|text| shown(&text, TEXT_MAX_CHARS, |c| char::is_control(c) && !breaks(c))))
}

pub(super) fn one_line(text: String) -> String {
    shown(&text, LINE_MAX_CHARS, |c| {
        c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
    })
}

/// `text` with a space for each character that is `hidden`, and with `…` as
/// the last of `max` characters when it has more.
fn shown(text: &str, max: usize, hidden: impl Fn(char) -> bool) -> String {
    let clean = |c| if hidden(c) { ' ' } else { c };
    if text.chars().count() <= max {
        return text.chars().map(clean).collect();
    }
    let mut cut: String = text.chars().take(max - 1).map(clean).collect();
    cut.push('…');
    cut
}
