//! The built-in lead's reply to a message that a bot sent it from a channel.
//! It is the only way from the lead to that channel (see `app::bot`).

use rho_protocol::SessionId;
use rho_sdk::tool::{
    OperationKind, PreparedToolInvocation, ToolError, ToolErrorKind, ToolMetadata, ToolOutput,
};
use serde_json::{json, Value};

use crate::app::bot::BotRegistry;

pub(super) const ACTION: &str = "reply";

pub(super) fn metadata() -> ToolMetadata {
    ToolMetadata::new().operation(OperationKind::Other("channel reply".into()))
}

pub(super) fn extend_schema(schema: &mut Value) {
    let properties = &mut schema["properties"];
    let action = &mut properties["action"];
    if let Some(actions) = action["enum"].as_array_mut() {
        actions.push(ACTION.into());
    }
    let described = action["description"].as_str().unwrap_or_default();
    action["description"] = format!("{described} reply: send `text` back for the Discord request `reply_to`, once. A bot posts about it where other people read it.").into();
    properties["reply_to"] = json!({"type": "string", "description": "For reply: the id the Discord request gave for it"});
    properties["text"] = json!({"type": "string", "description": "For reply: the result, or why there is none. Only what may be public"});
}

pub(super) fn prepare<'a>(
    bots: BotRegistry,
    lead: SessionId,
    arguments: &Value,
) -> Result<PreparedToolInvocation<'a>, ToolError> {
    let named = |name: &str| {
        let value = arguments[name].as_str().map(str::trim);
        let value = value.filter(|value| !value.is_empty()).map(str::to_owned);
        value.ok_or_else(|| {
            let why = format!("reply needs `{name}`");
            ToolError::new(ToolErrorKind::InvalidArguments, why)
        })
    };
    let (id, text) = (named("reply_to")?, named("text")?);
    // It changes only the bot's record, as the channel's own tools do.
    Ok(PreparedToolInvocation::resource_aware(
        [],
        [],
        metadata(),
        move |_| {
            Box::pin(async move {
                bots.lead_replied(&lead, &id, &text)
                    .map(|()| {
                        ToolOutput::text(
                            "Sent to the channel's bot. This request takes no more replies.",
                        )
                    })
                    .map_err(|why| ToolError::new(ToolErrorKind::Execution, why))
            })
        },
    ))
}
