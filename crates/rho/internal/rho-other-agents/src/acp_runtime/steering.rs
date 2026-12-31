//! ACP steering: deliver a parent message into the turn that is running.
//!
//! Agents speak one of three [`Dialect`]s for it. Whatever an agent says,
//! a message it does not say it took falls back to Rho's next-turn queue,
//! so a message is never silently lost.

use agent_client_protocol::{
    v1::schema::{Meta, PromptRequest, SessionId},
    Error, UntypedMessage,
};
use serde_json::{json, Value};

use super::connection;
use crate::cli_runtime::parent_messages::ParentMessage;

/// How an agent takes a message into its running turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dialect {
    /// `_session/steering`, as claude-agent-acp serves it, for an agent that
    /// opts in with `InitializeResponse._meta.steering.supported`. Rho asks
    /// with `idleBehavior: "promptRequired"`, so the answer says whether
    /// the turn in flight took the message.
    Answered,
    /// `_session/steer`, as Kiro serves it unadvertised: the answer says
    /// only that the message is queued, under an id by which the agent later
    /// says what became of it ([`Fate`]). `_session/steer/clear` takes back
    /// what is still queued.
    Queued,
    /// Another `session/prompt`, images and all, as agy takes one
    /// unadvertised (since 1.5.0, its first release that speaks ACP). It
    /// answers the prompt before it at once, with `end_turn`, though the
    /// turn goes on: the turn's end answers the last prompt it took.
    Prompt,
}

/// What became of a message the agent queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fate {
    /// Part of the running turn.
    Injected,
    /// Out of the queue, and in no turn.
    Dropped,
}

impl Dialect {
    /// Whether the agent whose `initialize` carried `meta` steers.
    pub(super) fn supported(self, meta: Option<&Meta>) -> bool {
        match self {
            Self::Answered => {
                meta.and_then(|meta| meta.get("steering"))
                    .and_then(|steering| steering.get("supported"))
                    .and_then(Value::as_bool)
                    == Some(true)
            }
            Self::Queued | Self::Prompt => true,
        }
    }

    pub(super) fn method(self) -> &'static str {
        match self {
            Self::Answered => "_session/steering",
            Self::Queued => "_session/steer",
            Self::Prompt => "session/prompt",
        }
    }

    pub(super) fn request(
        self,
        session_id: &SessionId,
        message: &ParentMessage,
    ) -> Result<UntypedMessage, Error> {
        let params = match self {
            Self::Answered => json!({
                "sessionId": session_id,
                "prompt": [{"type": "text", "text": message.framed()}],
                "_meta": {"steering": {"idleBehavior": "promptRequired"}},
            }),
            Self::Queued => json!({"sessionId": session_id, "message": message.framed()}),
            Self::Prompt => {
                let blocks = connection::v1_blocks(message.content());
                let prompt = PromptRequest::new(session_id.clone(), blocks);
                return UntypedMessage::new(self.method(), prompt);
            }
        };
        UntypedMessage::new(self.method(), params)
    }

    /// Reads the agent's answer to [`Self::request`]. One it does not
    /// understand means the running turn did not take the message.
    pub(super) fn delivery(self, reply: &Value) -> Delivery {
        match self {
            // `promptRequired` and the legacy `startedNewTurn` too.
            Self::Answered => match reply["outcome"].as_str() {
                Some("injected") => Delivery::Injected,
                _ => Delivery::NextTurn,
            },
            Self::Queued => match (reply["queued"].as_bool(), reply["messageId"].as_str()) {
                (Some(true), Some(id)) => Delivery::Queued(id.to_owned()),
                _ => Delivery::NextTurn,
            },
            // An answer is to a prompt the agent took.
            Self::Prompt => Delivery::Injected,
        }
    }
}

/// Takes back every message still queued ([`Dialect::Queued`]).
pub(super) const CLEAR: &str = "_session/steer/clear";

pub(super) fn clear(session_id: &SessionId) -> Result<UntypedMessage, Error> {
    UntypedMessage::new(CLEAR, json!({"sessionId": session_id}))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Delivery {
    /// Part of the running turn.
    Injected,
    /// Not delivered; send it as the next turn.
    NextTurn,
    /// Queued under this id, whose [`Fate`] the agent tells later.
    Queued(String),
}
