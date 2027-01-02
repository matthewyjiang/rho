//! A session's queue: messages sent during a turn
//! ([`super::SessionPromptQuery::queue`]), which the daemon saves and gives
//! a turn of their own, in order. They run with no client connected.
//!
//! The queue runs on by itself after a turn that completed, and after the
//! daemon restarted or was updated. After any other end, such as a cancel,
//! a failure or a stopped daemon, it is held until a person sends the
//! session a message: that one runs first and the rest follow.
//!
//! To change a message, read it, remove it and send it again.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ClientRole, ContentBlock, MessageOrigin, SessionId, TurnId};

/// Read one message of a session's queue in full, loaded or not. One that
/// no longer waits, or that the caller may not read
/// ([`SessionQueueMessageParams::from`]), is
/// [`crate::ErrorCode::InvalidParams`].
pub const SESSION_QUEUE_READ: &str = "rho/session/queue/read";

/// Take one message out of a session's queue, loaded or not, so it never
/// runs. One that waits but that the caller may not remove
/// ([`SessionQueueMessageParams::from`]) is
/// [`crate::ErrorCode::InvalidParams`].
pub const SESSION_QUEUE_REMOVE: &str = "rho/session/queue/remove";

/// Ask every eligible shell currently running in the turn to move to the
/// background. Only a person's client may ask, for their own staged steer.
pub const SESSION_QUEUE_SEND_NOW: &str = "rho/session/queue/sendNow";

/// A session's whole queue, in the order it runs:
/// [`super::SessionEvent::Queue`] and
/// [`super::SessionAttachResponse::queue`] carry it, each replacing the last.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionQueue {
    /// Whether the messages wait for a person's next message rather than
    /// for the turn under way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<QueuedMessage>,
    /// Why the daemon could not run the first, as when the session does not
    /// open, on one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl SessionQueue {
    /// Builds it from each of its fields.
    pub fn new(held: bool, messages: Vec<QueuedMessage>, problem: Option<String>) -> Self {
        Self {
            held,
            messages,
            problem,
        }
    }
}

/// A message that waits in a session's queue, as a list shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct QueuedMessage {
    /// The turn it starts, which names it: the one its
    /// [`super::SESSION_PROMPT`] answered with, unless the daemon ended
    /// between the turn's start and its beginning; the message then waits
    /// under a new one.
    pub turn: TurnId,
    /// The start of its text, on one line. [`SESSION_QUEUE_READ`] answers
    /// with all of it.
    pub text: String,
    /// How many blocks it carries besides text, such as images.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attachments: u32,
    /// Who sent it, when the person did not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<MessageOrigin>,
    /// Whether it was sent for the turn under way to read
    /// ([`super::SessionPromptQuery::steer`]), also once that turn ended
    /// without.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub steer: bool,
    /// A person can request [`SESSION_QUEUE_SEND_NOW`] for this staged steer
    /// now. Replaced with each snapshot; not a promise of immediate delivery.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_send_now: bool,
    /// What the person replied or reacted to in a bot’s private chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<Box<super::PromptAbout>>,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

impl QueuedMessage {
    /// Builds one sent for a turn of its own; [`Self::steering`] makes it one
    /// for the turn under way.
    pub fn new(
        turn: TurnId,
        text: impl Into<String>,
        attachments: u32,
        from: Option<MessageOrigin>,
    ) -> Self {
        Self {
            turn,
            text: text.into(),
            attachments,
            from,
            steer: false,
            can_send_now: false,
            about: None,
        }
    }

    /// The message, sent for the turn under way ([`Self::steer`]).
    #[must_use]
    pub fn steering(self) -> Self {
        Self {
            steer: true,
            ..self
        }
    }
}

/// Params of `rho/session/queue/*`: one
/// message of `session`'s queue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionQueueMessageParams {
    #[serde(skip)]
    pub(crate) role: Option<ClientRole>,
    pub session: SessionId,
    /// The message, by [`QueuedMessage::turn`].
    pub turn: TurnId,
    /// The session that asks, which reaches only the messages it sent, as
    /// [`super::SessionPromptQuery::from`] names a sender. Absent, a
    /// person's client reaches every message, and an agent's none. A linked
    /// machine reaches those its own sessions sent, whatever this says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<SessionId>,
}

impl SessionQueueMessageParams {
    /// The message as a person's client names it.
    pub fn new(session: SessionId, turn: TurnId) -> Self {
        Self {
            role: None,
            session,
            turn,
            from: None,
        }
    }

    /// The message, asked for by session `from` ([`Self::from`]).
    #[must_use]
    pub fn asked_by(self, from: SessionId) -> Self {
        Self {
            from: Some(from),
            ..self
        }
    }

    /// Whether a person's client asks, naming no session. Known on the
    /// server alone, never read from the wire.
    pub fn from_person(&self) -> bool {
        self.role == Some(ClientRole::Frontend) && self.from.is_none()
    }
}

/// Result of [`SESSION_QUEUE_READ`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionQueueReadResponse {
    /// The message, as its prompt carried it
    /// ([`super::SessionPromptParams::content`]).
    pub content: Vec<ContentBlock>,
}

impl SessionQueueReadResponse {
    /// Builds it from each of its fields.
    pub fn new(content: Vec<ContentBlock>) -> Self {
        Self { content }
    }
}

/// Result of [`SESSION_QUEUE_SEND_NOW`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionQueueSendNowResponse {
    /// Whether any shell was signalled. It may have finished in the meantime.
    pub requested: bool,
}

impl SessionQueueSendNowResponse {
    pub fn new(requested: bool) -> Self {
        Self { requested }
    }
}

/// Result of [`SESSION_QUEUE_REMOVE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionQueueRemoveResponse {
    pub outcome: QueueRemoval,
}

impl SessionQueueRemoveResponse {
    /// Builds it from each of its fields.
    pub fn new(outcome: QueueRemoval) -> Self {
        Self { outcome }
    }
}

/// What became of a message [`SESSION_QUEUE_REMOVE`] names. Protocol minors
/// may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum QueueRemoval {
    /// It left the queue and never runs.
    Removed,
    /// Its turn started before the removal.
    Started,
    /// The queue holds no such message, as after an earlier removal.
    NotFound,
    /// A value a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
