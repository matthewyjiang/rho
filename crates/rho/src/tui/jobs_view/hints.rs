//! The key hints under `/jobs`.

use crate::tui::key_hints::{hint, Hint};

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
