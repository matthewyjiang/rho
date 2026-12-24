//! The key hints under a view that has more of them than a narrow terminal
//! shows: whole hints go, the least useful first, and none is cut off.

use super::display_width;

const SEPARATOR: &str = " · ";

/// One key and what it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Hint {
    text: &'static str,
    /// The hint with the lowest rank is dropped first.
    rank: u8,
}

pub(super) const fn hint(text: &'static str, rank: u8) -> Hint {
    Hint { text, rank }
}

/// `hints` in their order, without the least useful ones that do not fit in
/// `width` columns. The most useful one always stays.
pub(super) fn fit(hints: &[Hint], width: usize) -> String {
    let mut shown = hints.to_vec();
    loop {
        let texts: Vec<&str> = shown.iter().map(|hint| hint.text).collect();
        let line = texts.join(SEPARATOR);
        if shown.len() <= 1 || display_width(&line) <= width {
            return line;
        }
        let least = shown.iter().map(|hint| hint.rank).min();
        shown.retain(|hint| Some(hint.rank) != least);
    }
}
