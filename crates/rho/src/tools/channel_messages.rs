//! The `message_channel` and `react` tools: the only ways a bot channel's
//! session answers there (see `app::bot`).

use rho_gateways::discord::post::LONGEST;
use std::sync::Arc;

use rho_sdk::tool::{Tool, ToolContext, ToolFuture, ToolInvocation, ToolSecurity};
use serde::Deserialize;

use rho_bot::{ChannelSession, WorkTarget, LONGEST_TASK, POSTS};
use rho_sessions::tools::sdk_registry::StaticToolBundle;

use rho_sessions::tools::message_channel::{arguments, output, REACT, TOOL_NAME};
const START_WORK: &str = "start_work";

/// The tools of a session that answers in a channel.
pub(super) fn bundle(channel: ChannelSession) -> StaticToolBundle {
    StaticToolBundle::alone(vec![
        Arc::new(MessageChannel {
            channel: channel.clone(),
        }),
        Arc::new(React {
            channel: channel.clone(),
        }),
        Arc::new(StartWork { channel }),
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

impl Tool for MessageChannel {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        rho_sdk::model::ToolSpec {
            name: TOOL_NAME.into(),
            description: format!(
                "Send a message to where you were asked. Nobody there sees anything else you write. One answers most requests; a turn can send {POSTS}. Markdown works, tables don't. Of a text over {LONGEST} characters the beginning is shown, with the whole in a file."
            ),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "What to say"},
                    "mention": {
                        "type": "array",
                        "items": {"type": "string"},
                        "description": "Accounts to notify by id or name. Only for clarity or a needed notification, write @name where their part starts and list the same name here. Text alone never pings. It starts a turn of a bot, so @ one only when you need something from it, once a turn."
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
            output(TOOL_NAME, self.channel.post(&text, &mention).await)
        })
    }
}

impl Tool for React {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        rho_sdk::model::ToolSpec {
            name: REACT.into(),
            description:
                "Put one emoji on the message that asked you. It is enough for thanks, an ok or news that asks nothing. A question or a request needs words."
                    .into(),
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

struct StartWork {
    channel: ChannelSession,
}

// Its mode and its model are the owner's to choose.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum WantedWork {
    Project { folder: String, task: String },
    Existing { target: Existing, task: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Existing {
    Lead,
}

impl Tool for StartWork {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        rho_sdk::model::ToolSpec {
            name: START_WORK.into(),
            description: format!(
                "Request one task under the channel’s work approval setting. New sessions run in the mode the owner chose for the channel, or in a stricter one. Choose exactly one: folder for new Git work with results, or target=lead to send context to the designated existing lead, whose reply you are told if it sends one. Use the latter only when whoever @ed you now directly asks you to contact that lead. Never infer a destination from a folder. A task can have {LONGEST_TASK} characters."
            ),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "folder": {"type": "string", "description": "The top folder of a Git project you can read"},
                    "target": {"type": "string", "enum": ["lead"], "description": "The designated lead for this channel"},
                    "task": {"type": "string", "description": "What to do, and what the session needs to know from here. It sees at most this and the message that asked for it"}
                },
                "required": ["task"],
                "oneOf": [{"required": ["folder"]}, {"required": ["target"]}],
                "additionalProperties": false
            }),
        }
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([])
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let (target, task) = match arguments(invocation)? {
                WantedWork::Project { folder, task } => (WorkTarget::Project(folder), task),
                WantedWork::Existing {
                    target: Existing::Lead,
                    task,
                } => (WorkTarget::Lead, task),
            };
            output(
                START_WORK,
                self.channel
                    .start_work(
                        target,
                        &task,
                        crate::app::bot_links::ask::<rho_protocol::methods::BotLinkedFolderAsked>,
                    )
                    .await,
            )
        })
    }
}
