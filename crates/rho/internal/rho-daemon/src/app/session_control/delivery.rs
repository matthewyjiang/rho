//! What a failed message says of whether it arrived. An agent sends again
//! what it reads was not sent, so a message is called unsent only where the
//! daemon refused it or it never left; where the answer was lost, it may
//! have arrived ([`ControlError::MaybeSent`]).

use rho_protocol::{ClientError, ErrorCode, FrameError, SessionId};
use serde_json::{Map, Value};

use super::{error_code, router::Routed, Action, ControlError, DaemonError, MachineError};

/// The session a call of `action` with `arguments` sends a message, whose
/// lost answer leaves unknown whether it arrived.
pub(crate) fn messaged(action: Action, arguments: &Map<String, Value>) -> Option<SessionId> {
    match action {
        Action::Prompt | Action::Steer => arguments
            .get("session")
            .and_then(Value::as_str)
            .map(SessionId::new),
        Action::List
        | Action::Read
        | Action::New
        | Action::Done
        | Action::Cancel
        | Action::Wait
        | Action::Answer => None,
    }
}

/// Whether a request that failed with `error` may have reached the daemon
/// and been acted on: it was written, at least in part, and nothing the
/// daemon said is an answer to it.
pub(crate) fn unanswered(error: &ClientError) -> bool {
    match error {
        ClientError::Frame(FrameError::Io(_) | FrameError::Stalled { .. })
        | ClientError::Closed
        | ClientError::InvalidMessage(_)
        | ClientError::DecodeResult { .. } => true,
        ClientError::Rpc { error, .. } => matches!(
            error.error_code(),
            Some(
                // The daemon could not read a line, and can't say whose.
                ErrorCode::ParseError
                    | ErrorCode::InvalidRequest
                    // It stopped, or its handler died, before it could say:
                    // the turn may have saved the prompt by then.
                    | ErrorCode::DaemonStopping
                    | ErrorCode::InternalError
            )
        ),
        ClientError::Frame(FrameError::LineTooLong { .. })
        | ClientError::VersionMismatch(_)
        | ClientError::UnreadableHello(_)
        | ClientError::EncodeParams { .. } => false,
    }
}

impl Routed {
    /// `error` of a message to this session, named for what it is when the
    /// daemon held the message to the peer-conversation budget, or when no
    /// answer says whether it took the message.
    pub(super) fn message_error(&self, error: ControlError) -> ControlError {
        let unanswered = match &error {
            ControlError::Machine(MachineError::Dropped { machine, .. }) => {
                Some(format!("the link to {machine} dropped before it answered"))
            }
            ControlError::Daemon(DaemonError::Request(error)) if unanswered(error) => {
                Some(error.to_string())
            }
            _ => None,
        };
        if let Some(why) = unanswered {
            return ControlError::MaybeSent {
                session: self.shown(),
                why,
                kind: error.kind(),
            };
        }
        match (error_code(&error), &error) {
            (
                Some(ErrorCode::PeerConversationLimit),
                ControlError::Daemon(DaemonError::Request(ClientError::Rpc { error, .. })),
            ) => ControlError::PeerConversationLimit {
                session: self.shown(),
                message: error.message.clone(),
            },
            _ => error,
        }
    }
}

#[cfg(test)]
#[path = "delivery_tests.rs"]
mod tests;
