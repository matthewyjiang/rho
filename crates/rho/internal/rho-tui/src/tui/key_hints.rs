//! The key hints under a view that has more of them than a narrow terminal
//! shows: whole hints go, the least useful first, and none is cut off.

use std::borrow::Cow;

use super::display_width;

const SEPARATOR: &str = " · ";

/// One key and what it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hint {
    text: Cow<'static, str>,
    /// The hint with the lowest rank is dropped first.
    rank: u8,
}

pub(super) fn hint(text: impl Into<Cow<'static, str>>, rank: u8) -> Hint {
    let text = text.into();
    Hint { text, rank }
}

/// `hints` in their order, without the least useful ones that do not fit in
/// `width` columns. The most useful one always stays.
pub(super) fn fit(hints: &[Hint], width: usize) -> String {
    fit_lines(hints, width, /*count*/ 1).join(SEPARATOR)
}

/// As [`fit`], over up to `count` lines.
pub(super) fn fit_lines(hints: &[Hint], width: usize, count: usize) -> Vec<String> {
    let mut shown = hints.to_vec();
    loop {
        let mut lines: Vec<String> = Vec::new();
        for Hint { text, .. } in &shown {
            match lines.last_mut() {
                Some(line)
                    if display_width(line) + display_width(SEPARATOR) + display_width(text)
                        <= width =>
                {
                    line.push_str(SEPARATOR);
                    line.push_str(text);
                }
                _ => lines.push(text.to_string()),
            }
        }
        if shown.len() <= 1 || lines.len() <= count {
            return lines;
        }
        let least = shown.iter().map(|hint| hint.rank).min();
        shown.retain(|hint| Some(hint.rank) != least);
    }
}
