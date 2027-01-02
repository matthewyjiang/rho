//! Stopping a session ([`SESSION_CANCEL`]), by the turn it is meant for
//! where the client names one.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{SessionId, TurnId};

/// Cancel a session's turn in progress, if any.
pub const SESSION_CANCEL: &str = "rho/session/cancel";

/// Params of [`SESSION_CANCEL`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionCancelParams {
    pub session: SessionId,
    /// Stop only this turn. When it ended before the cancel came, nothing
    /// is stopped or held, so a stop never reaches the turn of the message
    /// that waited behind it. Absent, whichever turn is under way.
    ///
    /// A daemon without [`super::DaemonFeature::PromptQueue`] ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnId>,
}

impl SessionCancelParams {
    /// Stop whichever turn of `session` is under way.
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            turn: None,
        }
    }

    /// The cancel, of `turn` alone if one is named ([`Self::turn`]).
    pub fn of_turn(self, turn: Option<TurnId>) -> Self {
        Self { turn, ..self }
    }

    /// The cancel as a linked machine sends it, which names no turn, or
    /// [`crate::ErrorCode::InvalidParams`].
    pub(crate) fn unguarded(self) -> Result<Self, crate::RpcError> {
        match self.turn {
            None => Ok(self),
            Some(_) => Err(crate::RpcError::new(
                crate::ErrorCode::InvalidParams,
                "this cancel cannot name a turn",
            )),
        }
    }
}

/// Result of [`SESSION_CANCEL`]: the turn in progress, if any, has been
/// asked to stop. The turn saves what it did and ends
/// [`crate::JobState::Cancelled`], or [`crate::JobState::Interrupted`] when
/// the daemon is stopping; one already past its
/// [`super::SessionPromptParams::timeout_ms`] ends [`crate::JobState::TimedOut`].
/// A cancel that arrives before a prompted turn begins still cancels it,
/// and that prompt answers [`crate::ErrorCode::TurnEnded`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionCancelResponse {}
