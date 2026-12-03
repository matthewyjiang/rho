//! What the v2 client renders of its session's updates, as the v1 updates
//! rho's renderer takes, and how a v2 turn ends.
//!
//! The kinds whose wire shape v2 kept cross through [`bridge`]: the agent's
//! message and thought chunks, and usage. The rest are not rendered on v2:
//! the session's state ends turns ([`TurnEnd`]), and its config options are
//! checked against the mode fence ([`super::setup::check_mode`]).

use super::bridge;
use crate::acp_runtime::turn::{classify_stop, TurnClassification};
use agent_client_protocol::{v1::schema as v1, v2::schema as v2, Error};

/// The v1 update rho renders for `update`; `None` for a kind the v2 client
/// does not render.
pub(super) fn rendered(update: &v2::SessionUpdate) -> Option<Result<v1::SessionUpdate, Error>> {
    match update {
        v2::SessionUpdate::AgentMessageChunk(_)
        | v2::SessionUpdate::AgentThoughtChunk(_)
        | v2::SessionUpdate::UsageUpdate(_) => Some(bridge(update)),
        _ => None,
    }
}

/// How a v2 turn ended: the `idle` state that closed foreground work the
/// turn's prompt started.
pub(super) struct TurnEnd {
    pub(super) classification: TurnClassification,
    /// What the renderer labels the turn's end with; `None` for a stop
    /// reason v1 has no name for, which `detail` explains.
    pub(super) reason: Option<v1::StopReason>,
    pub(super) detail: Option<String>,
}

impl TurnEnd {
    /// An agent may leave the stop reason out (v2 makes it optional); a turn
    /// that ended without one ended as the agent meant it to. Once Rho sent
    /// `session/cancel`, the turn is stopped whatever the agent reports.
    pub(super) fn of(stop: Option<&v2::StopReason>, cancelled_by_us: bool) -> Self {
        let reason = match stop {
            None | Some(v2::StopReason::EndTurn) => Some(v1::StopReason::EndTurn),
            Some(v2::StopReason::MaxTokens) => Some(v1::StopReason::MaxTokens),
            Some(v2::StopReason::MaxTurnRequests) => Some(v1::StopReason::MaxTurnRequests),
            Some(v2::StopReason::Refusal) => Some(v1::StopReason::Refusal),
            Some(v2::StopReason::Cancelled) => Some(v1::StopReason::Cancelled),
            Some(_) => None,
        };
        if let Some(reason) = reason {
            return Self {
                classification: classify_stop(&reason, cancelled_by_us),
                reason: Some(reason),
                detail: None,
            };
        }
        let (classification, detail) = match stop {
            _ if cancelled_by_us => (TurnClassification::Stopped, None),
            Some(v2::StopReason::Error(stopped)) => (
                TurnClassification::Failure { subtype: "error" },
                Some(match stopped.error.as_deref() {
                    Some(failure) => format!("acp: the agent's turn failed: {}", failure.message),
                    None => "acp: the agent's turn failed".to_owned(),
                }),
            ),
            other => (
                TurnClassification::Invalid,
                Some(format!("acp: unknown stop reason {other:?}")),
            ),
        };
        Self {
            classification,
            reason: None,
            detail,
        }
    }
}

#[cfg(test)]
#[path = "updates_tests.rs"]
mod tests;
