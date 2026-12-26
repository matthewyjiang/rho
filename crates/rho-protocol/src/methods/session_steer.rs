//! Steering: input for a session's running turn, which it reads at its next
//! model request ([`crate::methods::SESSION_STEER`]), and taking back input it has
//! not read yet ([`crate::methods::SESSION_UNSTEER`]).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::SessionId;
use crate::methods::{ContentBlock, IdempotencyKey, PermissionMode, SteerId, TurnId};

/// Params of [`SESSION_STEER`](super::SESSION_STEER).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionSteerParams {
    pub session: SessionId,
    /// Input for the running turn's next model request.
    pub text: String,
}

/// What [`SESSION_STEER`](super::SESSION_STEER)'s params carry: [`SessionSteerParams`], flat,
/// and what that struct cannot take in a protocol minor. A client that
/// sends only [`SessionSteerParams`] steers with text alone, as the person;
/// one that sends this type asks with [`crate::methods::SessionSteerQueried`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): replace SessionSteerParams::text with content: Vec<ContentBlock>, as a prompt carries, add from, idempotency_key, expected_turn and max_permission_mode to SessionSteerParams, and remove SessionSteerQuery, SessionSteerQueried and Service::steer_session_query.
///
/// `SessionSteerParams` has only public fields and is not
/// `#[non_exhaustive]`, so a field is a major change. Until then the schema
/// publishes [`SESSION_STEER`](super::SESSION_STEER)'s params as this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionSteerQuery {
    #[serde(skip)]
    pub(crate) role: Option<crate::methods::ClientRole>,
    #[serde(flatten)]
    pub params: SessionSteerParams,
    /// Blocks the steer's user message carries after `params.text`, as a
    /// prompt's `content` carries them: [`ContentBlock::Image`],
    /// [`ContentBlock::Resource`] and [`ContentBlock::ResourceLink`], each
    /// checked and shown to the model as a prompt's is. With attachments,
    /// `params.text` may be empty, and the message is the attachments
    /// alone. Any other block, or an image a prompt would be refused for,
    /// is [`crate::ErrorCode::InvalidParams`]. A model without image input
    /// gets a note in place of each image, as it does a prompt's. Send them
    /// only to a daemon that names
    /// [`crate::methods::DaemonFeature::SteerAttachments`]: an earlier one ignores
    /// the field and steers with the text alone, or refuses the steer with
    /// [`crate::ErrorCode::InvalidParams`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ContentBlock>,
    /// The session whose turn sends the steer, as
    /// [`crate::methods::SessionPromptQuery::from`] names a prompt's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<SessionId>,
    /// The session on another machine whose turn sends the steer, as
    /// [`crate::methods::SessionPromptQuery::from_address`] names a prompt's.
    ///
    /// NEXT_MAJOR(rho-protocol): make SessionSteerQuery::from a SessionAddress and remove from_address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_address: Option<crate::methods::SessionAddress>,
    /// The client's name for this steer, which makes sending it again
    /// safe, as after a connection that closed before the answer came. A
    /// steer whose key an earlier steer on the session named stages
    /// nothing and answers with that steer's id, even after its turn
    /// ended, so it applies once. The daemon compares only the key, never
    /// the text. It knows a key while it has the session loaded, and the
    /// keys of the session's latest turn across unloads and restarts. A
    /// steer and a prompt naming the same key are unrelated. An empty key
    /// is [`crate::ErrorCode::InvalidParams`]. Send it only to a daemon that
    /// names [`crate::methods::DaemonFeature::SteerRetries`]: an earlier one
    /// ignores it and stages a steer sent again a second time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<IdempotencyKey>,
    /// Stage only in this turn. A different turn, or none taking input, is
    /// [`crate::ErrorCode::NotSteerable`]. A known [`Self::idempotency_key`]
    /// still answers with the original id without staging, even after the
    /// turn ends. Omit to steer whichever turn is taking input.
    ///
    /// Send only to a daemon advertising `session_uploads`: older daemons
    /// ignore the guard and may steer a later turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_turn: Option<TurnId>,
    /// The most permissive mode the session may run in for the steer to
    /// join its turn, as [`crate::methods::SessionGrant::max_permission_mode`]
    /// holds a prompt: above it, the steer is
    /// [`crate::ErrorCode::InvalidParams`] and stages nothing. Absent, any
    /// mode. Send it only to a daemon that names
    /// [`crate::methods::DaemonFeature::SteerModeCaps`]: an earlier one
    /// ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_permission_mode: Option<PermissionMode>,
}

impl SessionSteerQuery {
    /// Whether a person's client sent the steer, as
    /// [`crate::methods::SessionPromptQuery::from_person`] says of a prompt.
    pub fn from_person(&self) -> bool {
        self.role == Some(crate::methods::ClientRole::Frontend)
            && self.from.is_none()
            && self.from_address.is_none()
    }

    /// `params`, its message followed by `attachments`, naming no session
    /// as their sender.
    pub fn new(params: SessionSteerParams, attachments: Vec<ContentBlock>) -> Self {
        Self {
            params,
            attachments,
            from: None,
            from_address: None,
            idempotency_key: None,
            expected_turn: None,
            max_permission_mode: None,
            role: None,
        }
    }

    /// Restrict staging to `turn` ([`Self::expected_turn`]).
    #[must_use]
    pub fn with_expected_turn(mut self, turn: TurnId) -> Self {
        self.expected_turn = Some(turn);
        self
    }

    /// Refuse the steer while the session runs above `mode`
    /// ([`Self::max_permission_mode`]).
    #[must_use]
    pub fn with_max_permission_mode(self, mode: PermissionMode) -> Self {
        Self {
            max_permission_mode: Some(mode),
            ..self
        }
    }

    /// The steer, sent again safely under `key` ([`Self::idempotency_key`]).
    #[must_use]
    pub fn with_idempotency_key(self, key: IdempotencyKey) -> Self {
        Self {
            idempotency_key: Some(key),
            ..self
        }
    }

    /// The steer, sent by `from`, a session of another machine
    /// ([`Self::from_address`]).
    #[must_use]
    pub fn sent_from(self, from: crate::methods::SessionAddress) -> Self {
        Self {
            from_address: Some(from),
            ..self
        }
    }

    /// The steer, sent by session `from` ([`Self::from`]), as
    /// [`crate::methods::SessionPromptQuery::sent_by`] sends a prompt.
    pub fn sent_by(self, from: SessionId) -> Self {
        Self {
            from: Some(from),
            ..self
        }
    }

    /// The steer as a service that takes text alone serves it: its params,
    /// or [`crate::ErrorCode::InvalidParams`] for attachments, a turn
    /// guard or a mode cap, which that service would otherwise drop.
    pub(crate) fn text_alone(self) -> Result<SessionSteerParams, crate::RpcError> {
        if self.expected_turn.is_some() {
            return Err(crate::RpcError::new(
                crate::ErrorCode::InvalidParams,
                "this daemon cannot restrict a steer to a specific turn",
            ));
        }
        if self.max_permission_mode.is_some() {
            return Err(crate::RpcError::new(
                crate::ErrorCode::InvalidParams,
                "this daemon cannot hold a steer to a permission mode",
            ));
        }
        if self.attachments.is_empty() {
            Ok(self.params)
        } else {
            Err(crate::RpcError::new(
                crate::ErrorCode::InvalidParams,
                "this daemon steers with text alone",
            ))
        }
    }
}

impl From<SessionSteerParams> for SessionSteerQuery {
    fn from(params: SessionSteerParams) -> Self {
        Self::new(params, Vec::new())
    }
}

/// Result of [`SESSION_STEER`](super::SESSION_STEER): the running turn accepted the input, which
/// applies at the turn's next model request as a
/// [`SessionEvent::UserMessage`] carrying `id`. A turn that ends first drops
/// it, unless the provider already took it: a client that never saw it apply
/// can offer it again.
///
/// No model request taking input is [`crate::ErrorCode::NotSteerable`], as
/// is a turn that ended before it accepted the input.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionSteerResponse {
    pub id: SteerId,
}

/// Params of [`SESSION_UNSTEER`](super::SESSION_UNSTEER).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionUnsteerParams {
    pub session: SessionId,
    /// The steer to withdraw, as [`SESSION_STEER`](super::SESSION_STEER) answered it.
    pub id: SteerId,
}

/// Result of [`SESSION_UNSTEER`](super::SESSION_UNSTEER). With no model request taking input, it
/// answers [`crate::ErrorCode::NotSteerable`] instead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionUnsteerResponse {
    pub outcome: UnsteerOutcome,
}

/// What [`SESSION_UNSTEER`](super::SESSION_UNSTEER) did with the steer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum UnsteerOutcome {
    /// Removed before it reached the conversation: it never applies.
    Withdrawn,
    /// The provider already took it ([`SessionEvent::SteeringDelivered`]):
    /// it still applies.
    Delivered,
    /// Already in the conversation.
    Applied,
    /// The running turn never accepted that id: another turn's, or one a
    /// turn dropped when it ended.
    NotFound,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
