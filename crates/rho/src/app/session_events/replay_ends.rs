//! The event a replay closes a saved turn with.

use rho_protocol::{PastEnd, SessionEvent as WireEvent};

use crate::session::settled_turn::{SettledTurn, TurnEnd};

/// How the turn `settled` tells of ended; `None` for an end a later rho
/// saved, which this one cannot name.
pub(crate) fn past_turn_end(settled: &SettledTurn) -> Option<WireEvent> {
    let end = match settled.end {
        TurnEnd::Completed => PastEnd::Answered,
        TurnEnd::Refused => PastEnd::Refused,
        TurnEnd::TokenLimit => PastEnd::TokenLimit,
        TurnEnd::StepLimit => PastEnd::StepLimit,
        TurnEnd::Cancelled => PastEnd::Stopped,
        TurnEnd::TimedOut => PastEnd::TimedOut,
        TurnEnd::Failed | TurnEnd::ReasoningDeadline => PastEnd::Failed,
        TurnEnd::Unknown => return None,
    };
    Some(WireEvent::PastTurnEnd {
        end,
        duration_ms: settled.took_ms,
        error: settled.failure.clone(),
    })
}
