//! Where a turn's rows begin in the history its run extends.

use rho_sdk::model::Message;

use crate::tools::todo::is_restatement;

/// What a turn's rows follow in history, which tells whether history still
/// extends the turn.
#[derive(Debug)]
pub(super) enum Anchor {
    /// The turn's input `message` at `at`: the model's copy of the user's
    /// message, or the last row of the history a continuation continues.
    Input { message: Message, at: usize },
    /// Nothing: a continuation of an empty conversation, whose rows begin
    /// history. `first` is the first of them once a save wrote it.
    Empty { first: Option<Message> },
}

impl Anchor {
    /// Where the turn's rows begin in `history`; `None` once history no
    /// longer extends the turn.
    pub(super) fn rows_start(&self, history: &[Message]) -> Option<usize> {
        match self {
            Self::Input { message, at } => (history.get(*at) == Some(message)).then_some(at + 1),
            Self::Empty { first: None } => Some(0),
            Self::Empty { first: Some(first) } => (history.first() == Some(first)).then_some(0),
        }
    }
}

/// The last row of `history` that a turn can follow, and where it is. Not a
/// checklist restatement: each compaction drops the last one's and may add
/// its own at the end.
pub(super) fn last_row(history: &[Message]) -> Option<(usize, &Message)> {
    history
        .iter()
        .enumerate()
        .rfind(|(_, row)| !is_restatement(row))
}
