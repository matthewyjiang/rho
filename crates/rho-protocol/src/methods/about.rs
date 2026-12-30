//! Replies and reactions in a bot's private chat.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::SearchLocation;

/// What a person's message is about. The client supplies the quote so the
/// bot can read it even after the conversation has been summarized.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PromptAbout {
    /// The original in this session. For a bot post, its tool call.
    pub message: SearchLocation,
    /// Who wrote the original.
    pub author: AboutAuthor,
    /// The original's text, not the reply.
    pub text: String,
    pub act: AboutAct,
}

/// Who wrote the quoted message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AboutAuthor {
    Person,
    Bot,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What the person did with the quoted message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AboutAct {
    Reply,
    /// Replaces any earlier reaction by the person on this message.
    Reaction {
        emoji: String,
    },
    ReactionRemoved {
        emoji: String,
    },
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl PromptAbout {
    /// Reply to either side of the chat.
    pub fn reply(message: SearchLocation, author: AboutAuthor, text: impl Into<String>) -> Self {
        Self {
            message,
            author,
            text: text.into(),
            act: AboutAct::Reply,
        }
    }

    /// Put `emoji` on a bot message.
    pub fn reaction(
        message: SearchLocation,
        text: impl Into<String>,
        emoji: impl Into<String>,
    ) -> Self {
        Self {
            message,
            author: AboutAuthor::Bot,
            text: text.into(),
            act: AboutAct::Reaction {
                emoji: emoji.into(),
            },
        }
    }

    /// Take `emoji` back from a bot message.
    pub fn reaction_removed(
        message: SearchLocation,
        text: impl Into<String>,
        emoji: impl Into<String>,
    ) -> Self {
        Self {
            message,
            author: AboutAuthor::Bot,
            text: text.into(),
            act: AboutAct::ReactionRemoved {
                emoji: emoji.into(),
            },
        }
    }
}
