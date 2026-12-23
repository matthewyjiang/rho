//! The key hints under `/jobs`. A narrow terminal drops whole hints, the
//! least useful first, and never cuts one off.

use crate::tui::display_width;

const SEPARATOR: &str = " · ";

/// One key and what it does.
#[derive(Clone, Copy)]
pub(super) struct Hint {
    text: &'static str,
    /// The hint with the lowest rank is dropped first.
    rank: u8,
}

const fn hint(text: &'static str, rank: u8) -> Hint {
    Hint { text, rank }
}

pub(super) const BROWSE: &[Hint] = &[
    hint("↑↓", 0),
    hint("Enter attach", 6),
    hint("m message", 4),
    hint("c cancel", 3),
    hint("n new", 2),
    hint("/ filter", 1),
    hint("Tab next ask", 5),
    hint("Esc close", 7),
];

/// While the selected job waits on an approval.
pub(super) const ASK: &[Hint] = &[
    hint("y allow once", 5),
    hint("a allow for session", 3),
    hint("d deny", 4),
    hint("↑↓", 0),
    hint("Enter attach", 1),
    hint("Esc close", 2),
];

pub(super) const INPUT: &[Hint] = &[hint("Enter confirm", 1), hint("Esc cancel", 0)];

pub(super) const NEW: &[Hint] = &[
    hint("Enter confirm", 2),
    hint("Tab worktree", 0),
    hint("Esc cancel", 1),
];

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
