//! The `message_channel` tool: the one way a bot channel's session says
//! something there (see `app::bot`).

use std::sync::Arc;

use rho_sdk::tool::{
    OperationKind, Tool, ToolContext, ToolError, ToolErrorKind, ToolFuture, ToolInvocation,
    ToolMetadata, ToolOutput, ToolSecurity,
};
use serde::Deserialize;

use super::{
    code_mode::ContextExposure,
    sdk_registry::{StaticToolBundle, ToolBundle},
};
use crate::app::bot::{ChannelSession, ChatSession};

pub(crate) const TOOL_NAME: &str = "message_channel";

/// The tool of a session that answers in a channel.
pub(super) fn bundle(channel: ChannelSession) -> StaticToolBundle {
    StaticToolBundle::new(vec![Arc::new(MessageChannel { channel })])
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

impl Tool for MessageChannel {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        rho_sdk::model::ToolSpec {
            name: TOOL_NAME.into(),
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
            let Arguments { text, mention } = serde_json::from_value(invocation.into_arguments())
                .map_err(|error| {
                ToolError::new(ToolErrorKind::InvalidArguments, error.to_string())
            })?;
            let mention = mention.unwrap_or_default();
            let posted = self.channel.post(&text, &mention).await;
            let said = posted.map_err(|why| ToolError::new(ToolErrorKind::Execution, why))?;
            let metadata = ToolMetadata::new().operation(OperationKind::Other(TOOL_NAME.into()));
            Ok(ToolOutput::text(said).metadata(metadata))
        })
    }
}

/// The tool of the bot's private chat. A bundle of its own, as no script
/// may call it.
pub(crate) struct ChatBundle([Arc<dyn Tool>; 1]);

pub(crate) fn chat_bundle(chat: ChatSession) -> ChatBundle {
    ChatBundle([Arc::new(MessageChat { chat })])
}

impl ToolBundle for ChatBundle {
    fn tools(&self) -> &[Arc<dyn Tool>] {
        &self.0
    }

    fn context_exposure(&self) -> ContextExposure {
        ContextExposure::Alone
    }
}

struct MessageChat {
    chat: ChatSession,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChatArguments {
    text: String,
}

impl Tool for MessageChat {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        rho_sdk::model::ToolSpec {
            name: TOOL_NAME.into(),
            description:
                "Send your owner a message in this chat. It is all they see of what you write."
                    .into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "What to say, in Markdown"}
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
            let ChatArguments { text } = serde_json::from_value(invocation.into_arguments())
                .map_err(|error| {
                    ToolError::new(ToolErrorKind::InvalidArguments, error.to_string())
                })?;
            let said = self.chat.say(&text);
            said.map_err(|why| ToolError::new(ToolErrorKind::Execution, why))?;
            let metadata = ToolMetadata::new().operation(OperationKind::Other(TOOL_NAME.into()));
            Ok(ToolOutput::text("Sent.").metadata(metadata))
        })
    }
}
