//! The `message_channel` tool: the one way a bot channel's session says
//! something there (see `app::bot`).

use std::sync::Arc;

use rho_sdk::tool::{
    OperationKind, Tool, ToolContext, ToolError, ToolErrorKind, ToolFuture, ToolInvocation,
    ToolMetadata, ToolOutput, ToolSecurity,
};
use serde::Deserialize;

use crate::app::bot::ChannelSession;

pub(crate) const TOOL_NAME: &str = "message_channel";

pub(super) fn bundle(channel: ChannelSession) -> super::sdk_registry::StaticToolBundle {
    super::sdk_registry::StaticToolBundle::new(vec![Arc::new(MessageChannel { channel })])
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
