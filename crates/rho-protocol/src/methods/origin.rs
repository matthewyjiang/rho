//! Who wrote a user message the person did not: another session, through
//! session control, or rho itself. Session control names the sender on its
//! prompt ([`SessionPromptQuery::from`]) and steer
//! ([`super::SessionSteerQuery::from`]), and the daemon sends the origin
//! beside the message's event ([`super::SessionEventEnvelope::origin`],
//! [`super::HistoryEvent::origin`]), so a client can show such a message as
//! what it is rather than as the person's own.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{SessionId, SessionPromptParams};

/// Who wrote a user message, when the person did not. A message without
/// one is the person's, or comes from a daemon that does not name
/// [`super::DaemonFeature::MessageOrigins`]. Protocol minors may add kinds,
/// and fields to each kind: build one with [`Self::session`] or
/// [`Self::rho`], and match a kind with `..`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum MessageOrigin {
    /// Another session sent it with session control's prompt or steer.
    #[non_exhaustive]
    Session {
        id: SessionId,
        /// The sending session's title as it was when it sent the message;
        /// later renames leave it. Absent while that session had none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// Rho wrote it, for the reason `notice` names.
    #[non_exhaustive]
    Rho { notice: RhoNotice },
    /// A kind a newer daemon sends that this crate does not know; daemons
    /// never send it. The person did not write the message: show it as not
    /// theirs, naming no sender.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl MessageOrigin {
    /// Session `id` sent the message, titled `title` then, if it had one.
    pub fn session(id: SessionId, title: Option<String>) -> Self {
        Self::Session { id, title }
    }

    /// Rho wrote the message, for the reason `notice` names.
    pub fn rho(notice: RhoNotice) -> Self {
        Self::Rho { notice }
    }
}

/// Why rho wrote a user message. Protocol minors may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RhoNotice {
    /// It continues a turn a daemon restart cut short.
    Restart,
    /// It tells the session, in a turn of its own, of something that
    /// happened outside its turns, such as a subagent's result.
    Notification,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it. Rho still wrote the message: show it as rho's.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What [`super::SESSION_PROMPT`]'s params carry: [`SessionPromptParams`],
/// flat, and what that struct cannot take in a protocol minor. A client
/// that sends only [`SessionPromptParams`] prompts as the person; one that
/// sends this type asks with [`super::SessionPromptQueried`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): fold SessionPromptQuery::from into PromptAuthor as Session { id } and remove SessionPromptQuery, SessionPromptQueried and Service::answer_prompt_query.
///
/// `SessionPromptParams` has only public fields and is not
/// `#[non_exhaustive]`, so a field is a major change. Until then the schema
/// publishes [`super::SESSION_PROMPT`]'s params as this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionPromptQuery {
    #[serde(flatten)]
    pub params: SessionPromptParams,
    /// The session whose turn sends the prompt, as session control names
    /// it. `params.author` still decides whether the daemon saves and shows
    /// the prompt as a user message; `from` decides whose message it is.
    /// The daemon saves it with the message, marks the message with it
    /// ([`super::SessionEventEnvelope::origin`]), and tells the model which
    /// session wrote the message. It takes it as said, as it takes
    /// [`super::SessionNewParams::parent`], so nothing it grants rests on
    /// it. A prompt from [`super::PromptAuthor::Client`] saves no message,
    /// and a daemon that does not name
    /// [`super::DaemonFeature::MessageOrigins`] ignores `from`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<SessionId>,
}

impl SessionPromptQuery {
    /// `params`, from the person.
    pub fn new(params: SessionPromptParams) -> Self {
        Self { params, from: None }
    }

    /// The prompt, sent by session `from` ([`Self::from`]).
    pub fn sent_by(self, from: SessionId) -> Self {
        Self {
            from: Some(from),
            ..self
        }
    }
}

impl From<SessionPromptParams> for SessionPromptQuery {
    fn from(params: SessionPromptParams) -> Self {
        Self::new(params)
    }
}
