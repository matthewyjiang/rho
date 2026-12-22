//! Protocol terminal classification; process exit is not an ACP stop reason.

use agent_client_protocol::v1::schema::StopReason;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TurnClassification {
    Success,
    Failure {
        subtype: &'static str,
    },
    /// The agent ended the turn with an error of its own, which v2 can
    /// report as a stop reason; `message` is the agent's account of it, and
    /// `wants_sign_in` whether it asks for a sign-in.
    AgentFailed {
        message: Option<String>,
        wants_sign_in: bool,
    },
    /// The agent failed the turn because nobody is signed in to it, as
    /// `message` tells people in Rho's words.
    SignedOut {
        message: String,
    },
    Stopped,
    Invalid,
}

/// Once Rho sent `session/cancel`, the run is stopped whatever the agent
/// reports: an `end_turn` already in flight must not turn a cancel into Ok.
pub(super) fn classify_stop(stop: &StopReason, cancelled_by_us: bool) -> TurnClassification {
    if cancelled_by_us {
        return TurnClassification::Stopped;
    }
    match stop {
        StopReason::EndTurn => TurnClassification::Success,
        StopReason::MaxTokens => TurnClassification::Failure {
            subtype: "max_tokens",
        },
        StopReason::MaxTurnRequests => TurnClassification::Failure {
            subtype: "max_turn_requests",
        },
        StopReason::Refusal => TurnClassification::Failure { subtype: "refusal" },
        StopReason::Cancelled => TurnClassification::Failure {
            subtype: "cancelled",
        },
        _ => TurnClassification::Invalid,
    }
}

impl TurnClassification {
    /// What a run reports for a turn that ended without success; `None` for
    /// success and for a cancel Rho asked for.
    pub(super) fn failure_detail(&self) -> Option<String> {
        match self {
            Self::Success | Self::Stopped => None,
            Self::Failure {
                subtype: "cancelled",
            } => Some("acp: agent cancelled the turn".into()),
            Self::Failure { subtype } => Some(format!("acp: turn ended with {subtype}")),
            Self::AgentFailed {
                message: Some(message),
                ..
            } => Some(format!("acp: the agent's turn failed: {message}")),
            Self::AgentFailed { message: None, .. } => Some("acp: the agent's turn failed".into()),
            Self::SignedOut { message } => Some(message.clone()),
            Self::Invalid => Some("acp: invalid stop reason".into()),
        }
    }
}

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
