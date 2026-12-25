//! The `message_channel` and `react` tools: the only ways a bot channel's
//! session answers there (see `app::bot`).

use std::sync::Arc;

use rho_sdk::tool::{
    OperationKind, Tool, ToolContext, ToolError, ToolErrorKind, ToolFuture, ToolInvocation,
    ToolMetadata, ToolOutput, ToolSecurity,
};
use serde::{de::DeserializeOwned, Deserialize};

use crate::app::bot::ChannelSession;

const MESSAGE_CHANNEL: &str = "message_channel";
const REACT: &str = "react";

pub(super) fn bundle(channel: ChannelSession) -> super::sdk_registry::StaticToolBundle {
    super::sdk_registry::StaticToolBundle::new(vec![
        Arc::new(MessageChannel {
            channel: channel.clone(),
        }),
        Arc::new(React { channel }),
    ])
}

struct MessageChannel {
    channel: ChannelSession,
}

// No channel among them: it is always the session's own, or its thread the
// turn is for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    text: String,
    #[serde(default)]
    mention: Option<Vec<String>>,
}

struct React {
    channel: ChannelSession,
}

// No message among them: it is always the @ the turn answers.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reaction {
    emoji: String,
}

fn arguments<T: DeserializeOwned>(invocation: ToolInvocation) -> Result<T, ToolError> {
    serde_json::from_value(invocation.into_arguments())
        .map_err(|error| ToolError::new(ToolErrorKind::InvalidArguments, error.to_string()))
}

fn output(tool: &str, said: Result<String, String>) -> Result<ToolOutput, ToolError> {
    let said = said.map_err(|why| ToolError::new(ToolErrorKind::Execution, why))?;
    let metadata = ToolMetadata::new().operation(OperationKind::Other(tool.into()));
    Ok(ToolOutput::text(said).metadata(metadata))
}

impl Tool for MessageChannel {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        rho_sdk::model::ToolSpec {
            name: MESSAGE_CHANNEL.into(),
            description:
                "Send a message to where you were asked. Nobody there sees anything else you write."
                    .into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "What to say"},
                    "mention": {
                        "type": "array",
                        "items": {"type": "string"},
                        "description": "Accounts to @, by id or name. Nothing in the text @s anyone."
                    }
                },
                "required": ["text"],
                "additionalProperties": false
            }),
        }
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([])
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let Arguments { text, mention } = arguments(invocation)?;
            let mention = mention.unwrap_or_default();
            output(MESSAGE_CHANNEL, self.channel.post(&text, &mention).await)
        })
    }
}

impl Tool for React {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        rho_sdk::model::ToolSpec {
            name: REACT.into(),
            description:
                "React with an emoji to the message that asked you, when it needs no words.".into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "emoji": {"type": "string", "description": "A standard emoji, such as 👍"}
                },
                "required": ["emoji"],
                "additionalProperties": false
            }),
        }
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([])
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let Reaction { emoji } = arguments(invocation)?;
            output(REACT, self.channel.react(&emoji).await)
        })
    }
}
