//! ACP steering: deliver a parent message into the turn that is running.
//!
//! Agents speak one of two [`Dialect`]s for it. Whatever an agent says,
//! a message it does not say it took falls back to Rho's next-turn queue,
//! so a message is never silently lost.

use agent_client_protocol::{
    v1::schema::{Meta, SessionId},
    Error, UntypedMessage,
};
use serde_json::{json, Value};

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
            Self::Queued => true,
        }
    }

    pub(super) fn method(self) -> &'static str {
        match self {
            Self::Answered => "_session/steering",
            Self::Queued => "_session/steer",
        }
    }

    pub(super) fn request(
        self,
        session_id: &SessionId,
        text: &str,
    ) -> Result<UntypedMessage, Error> {
        let params = match self {
            Self::Answered => json!({
                "sessionId": session_id,
                "prompt": [{"type": "text", "text": text}],
                "_meta": {"steering": {"idleBehavior": "promptRequired"}},
            }),
            Self::Queued => json!({"sessionId": session_id, "message": text}),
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
