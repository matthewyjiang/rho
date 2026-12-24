//! JSON as the browser writes it, which may escape half of a character.

use serde::de::DeserializeOwned;
use std::ops::Range;

/// Decodes `json`. JavaScript strings may hold half of a surrogate pair, as
/// `"😀".slice(0, 1)` does, and the browser passes one on as an escape that
/// is no Unicode text. Such a half reads as U+FFFD.
pub(crate) fn decode<T: DeserializeOwned>(json: &[u8]) -> serde_json::Result<T> {
    serde_json::from_slice(json).or_else(|error| {
        let halves = lone_surrogates(json);
        if halves.is_empty() {
            return Err(error);
        }
        let mut repaired = json.to_vec();
        for half in halves {
            repaired[half].copy_from_slice(br"\ufffd");
        }
        serde_json::from_slice(&repaired)
    })
}

/// Where `json` escapes a surrogate without its other half.
fn lone_surrogates(json: &[u8]) -> Vec<Range<usize>> {
    const ESCAPE: usize = r"\uXXXX".len();
    let unit = |at: usize| {
        let digits = json.get(at..at + ESCAPE)?.strip_prefix(br"\u")?;
        u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    };
    let mut lone = Vec::new();
    let mut at = 0;
    while at < json.len() {
        if json[at] != b'\\' {
            at += 1;
            continue;
        }
        at += match unit(at) {
            Some(0xD800..=0xDBFF) if matches!(unit(at + ESCAPE), Some(0xDC00..=0xDFFF)) => {
                2 * ESCAPE
            }
            Some(0xD800..=0xDFFF) => {
                lone.push(at..at + ESCAPE);
                ESCAPE
            }
            Some(_) => ESCAPE,
            // Another escape, such as `\\`, which may stand before a `u`.
            None => 2,
        };
    }
    lone
}

#[cfg(test)]
#[path = "json_tests.rs"]
mod tests;
