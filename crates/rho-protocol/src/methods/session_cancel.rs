//! Stopping a session ([`SESSION_CANCEL`]), by the turn it is meant for
//! where the client names one.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Method, SessionId, TurnId};

/// Cancel a session's turn in progress, if any.
pub const SESSION_CANCEL: &str = "rho/session/cancel";

/// Params of [`SESSION_CANCEL`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionCancelParams {
    pub session: SessionId,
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

/// What [`SESSION_CANCEL`]'s params carry: [`SessionCancelParams`], flat,
/// and what that struct cannot take in a protocol minor.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add turn to SessionCancelParams and remove SessionCancelQuery, SessionCancelQueried and QueueService::stop_turn.
///
/// `SessionCancelParams` has only public fields and is not
/// `#[non_exhaustive]`, so a field is a major change. Until then the schema
/// publishes [`SESSION_CANCEL`]'s params as this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionCancelQuery {
    #[serde(flatten)]
    pub params: SessionCancelParams,
    /// Stop only this turn. When it ended before the cancel came, nothing
    /// is stopped or held, so a stop never reaches the turn of the message
    /// that waited behind it. Absent, whichever turn is under way.
    ///
    /// A daemon without [`super::DaemonFeature::PromptQueue`] ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnId>,
}

impl SessionCancelQuery {
    /// `params`, for turn `turn` alone ([`Self::turn`]).
    pub fn of_turn(params: SessionCancelParams, turn: TurnId) -> Self {
        Self {
            params,
            turn: Some(turn),
        }
    }

    /// The cancel as a linked machine sends it, which names no turn, or
    /// [`crate::ErrorCode::InvalidParams`].
    pub(crate) fn unguarded(self) -> Result<SessionCancelParams, crate::RpcError> {
        match self.turn {
            None => Ok(self.params),
            Some(_) => Err(cannot_name_a_turn()),
        }
    }
}

/// The refusal of a cancel that names a turn, where only a whole session can
/// be stopped.
pub(crate) fn cannot_name_a_turn() -> crate::RpcError {
    crate::RpcError::new(
        crate::ErrorCode::InvalidParams,
        "this cancel cannot name a turn",
    )
}

impl From<SessionCancelParams> for SessionCancelQuery {
    fn from(params: SessionCancelParams) -> Self {
        Self { params, turn: None }
    }
}

/// [`SESSION_CANCEL`] as the daemon reads it, which
/// [`crate::Client::request`] sends whole: [`SessionCancelQuery`], where
/// [`super::SessionCancel`] sends its [`SessionCancelParams`] alone. The
/// schema publishes the method once, under [`super::SessionCancel`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add turn to SessionCancelParams and remove SessionCancelQuery, SessionCancelQueried and QueueService::stop_turn.
pub struct SessionCancelQueried;

impl Method for SessionCancelQueried {
    const NAME: &'static str = SESSION_CANCEL;
    type Params = SessionCancelQuery;
    type Result = SessionCancelResponse;
}
