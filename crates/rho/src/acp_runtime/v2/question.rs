//! A question the agent asks after its turn ends
//! ([`AcpAgentPolicy::asks_after_turn`]): its turn's message says it asks
//! one, the turn goes `idle`, and only then does the question's request
//! arrive, whose answer starts a turn of the agent's own. A run that ended
//! at that `idle` would leave the question unasked, so it waits for the
//! request, then for the turn the answer starts.
//!
//! [`AcpAgentPolicy::asks_after_turn`]: crate::acp_runtime::policy::AcpAgentPolicy::asks_after_turn

use std::time::Duration;
use tokio::time::Instant;

/// How long the run waits for the turn the question's answer starts, from
/// the turn's `idle` or the latest ask or answer, while no ask is with the
/// person. Receipt (Devin CLI 3000.16.16): the request arrived in the
/// second the turn went `idle`, and the turn started in the second the
/// answer went out; 10 s is ten times that resolution.
pub(super) const ASK_AFTER_TURN_BUDGET: Duration = Duration::from_secs(10);

/// Where the run is with the question of the latest turn. The question's
/// request reaches the run apart from the session's updates, so it may be
/// read even before the message that announced it: the run only waits,
/// and an ask with the person holds the wait (`turns`).
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) enum Question {
    #[default]
    None,
    /// The working turn's message asks one.
    Asked,
    /// The turn ended on it: the run waits until `deadline` for the turn
    /// its answer starts.
    Awaiting { deadline: Instant },
}

impl Question {
    /// The working turn's message asks a question after the turn.
    pub(super) fn asked(&mut self) {
        *self = Self::Asked;
    }

    /// A turn starts; `true` when the run waited for it.
    pub(super) fn turn_started(&mut self) -> bool {
        matches!(std::mem::take(self), Self::Awaiting { .. })
    }

    /// The turn ended well at `now`; `true` when the run waits for the
    /// question it asked.
    pub(super) fn turn_ended(&mut self, now: Instant) -> bool {
        match std::mem::take(self) {
            Self::Asked => {
                *self = Self::Awaiting {
                    deadline: now + ASK_AFTER_TURN_BUDGET,
                };
                true
            }
            Self::None | Self::Awaiting { .. } => false,
        }
    }

    /// The agent asked, or the person answered, at `now`: the wait starts
    /// over.
    pub(super) fn heard(&mut self, now: Instant) {
        if let Self::Awaiting { deadline } = self {
            *deadline = now + ASK_AFTER_TURN_BUDGET;
        }
    }

    /// When the run stops waiting for the question, if it does.
    pub(super) fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Awaiting { deadline } => Some(*deadline),
            Self::None | Self::Asked => None,
        }
    }

    /// The run stops waiting: why, as a notice.
    pub(super) fn expired(&mut self) -> String {
        *self = Self::None;
        format!(
            "acp: the agent ended its turn on a question, and no turn followed within the after-turn question budget {} s",
            ASK_AFTER_TURN_BUDGET.as_secs(),
        )
    }
}
