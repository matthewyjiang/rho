//! Where a turn's rows begin in the history its run extends.

use rho_sdk::model::Message;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Followed {
    /// History extends this turn; this many of its rows are written,
    /// with `counted` replies and steers among them.
    Tracking { written: usize, counted: Counted },
    /// History stopped extending this turn, so its reply must be shown from
    /// the run outcome instead.
    Lost,
}

/// Model replies and steers among a turn's rows, which `TurnKeys`
/// numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counted {
    pub(super) replies: u32,
    pub(super) steers: u32,
}
