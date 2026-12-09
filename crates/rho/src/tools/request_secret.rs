//! The `request_secret` tool: asks the person, through their client's masked
//! prompt, for a secret the agent needs, which the commands the session runs
//! then get as the environment variable it names, until the turn ends
//! ([`crate::session_secrets`]).
//!
//! The value never reaches the tool. The host shows the ask, gives what the
//! person types to the session's environment itself, and answers only
//! whether it did, so the value stays out of the model's context, the
//! transcript, and hooks; tool text that echoes it shows `[secret NAME]`.
//!
//! This module also holds what every secret ask shares with the host that
//! answers it: the request, its outcome, and the channel between them.

use std::sync::Arc;

use rho_sdk::{
    model::ToolSpec,
    tool::{
        Tool, ToolContext, ToolError, ToolErrorKind, ToolFuture, ToolInvocation, ToolOutput,
        ToolSecurity,
    },
    ToolCallId,
};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{mpsc, oneshot};

use super::sdk_registry::StaticToolBundle;
use crate::session_secrets::{EnvName, SecretTurn};

pub(crate) const TOOL_NAME: &str = "request_secret";

/// A secret the agent asks the person for from its call `call_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SecretRequest {
    pub(crate) call_id: ToolCallId,
    pub(crate) reason: Option<String>,
    pub(crate) target: SecretTarget,
}

/// Where what the person types goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SecretTarget {
    /// The session's commands, as the variable `name`, until `turn`, the
    /// turn that asked, ends (`request_secret`).
    Session { name: EnvName, turn: SecretTurn },
    /// The secret `name` that MCP server `server` reads, stored where
    /// `rho mcp secret set` stores it (`mcp_request_secret`).
    McpServer {
        server: String,
        name: String,
        /// What receives it, as config names the server when it asks.
        destination: rho_protocol::SecretDestination,
    },
}

/// A [`SecretRequest`] waiting on the host. Dropping `reply` unanswered
/// reports the call as cancelled.
pub(crate) struct PendingSecret {
    pub(crate) request: SecretRequest,
    pub(crate) reply: oneshot::Sender<SecretOutcome>,
}

/// How a secret ask ended. Never carries the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SecretOutcome {
    /// The host put the value where the request's target says.
    Given,
    Declined,
}

pub(crate) type SecretRequestSender = mpsc::UnboundedSender<PendingSecret>;
pub(crate) type SecretRequestReceiver = mpsc::UnboundedReceiver<PendingSecret>;

/// One session's channel for secret asks: every secret tool sends on it,
/// and the host takes its receiver for each prompt. Empty until a tool
/// takes a sender.
#[derive(Default)]
pub(crate) struct SecretAskChannel {
    sender: Option<SecretRequestSender>,
    /// What the host answers, while no prompt holds it.
    receiver: Option<SecretRequestReceiver>,
}

impl SecretAskChannel {
    /// Where a secret tool sends its asks, opening the channel the first
    /// time.
    pub(crate) fn sender(&mut self) -> SecretRequestSender {
        self.sender
            .get_or_insert_with(|| {
                let (sender, receiver) = mpsc::unbounded_channel();
                self.receiver = Some(receiver);
                sender
            })
            .clone()
    }

    /// Takes the asks the host answers, for one prompt.
    pub(crate) fn take(&mut self) -> Option<SecretRequestReceiver> {
        self.receiver.take()
    }

    /// Hands back what [`Self::take`] took.
    pub(crate) fn restore(&mut self, receiver: Option<SecretRequestReceiver>) {
        if receiver.is_some() {
            self.receiver = receiver;
        }
    }
}

/// Sends `request` to the host and waits for how it ended, or for the call
/// to be cancelled.
pub(crate) async fn ask(
    requests: &SecretRequestSender,
    request: SecretRequest,
    context: &ToolContext,
) -> Result<SecretOutcome, ToolError> {
    let (reply, outcome) = oneshot::channel();
    requests
        .send(PendingSecret { request, reply })
        .map_err(|_| execution("this session's host cannot ask for secrets"))?;
    tokio::select! {
        biased;
        () = context.cancellation().cancelled() => Err(ToolError::cancelled()),
        outcome = outcome => outcome.map_err(|_| ToolError::cancelled()),
    }
}

/// Whether a session's host shows a person a secret ask masked, so the
/// session gets `request_secret`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SessionSecretAsks {
    Available,
    #[default]
    Unavailable,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    name: String,
    #[serde(default)]
    reason: Option<String>,
}

struct RequestSecretTool {
    requests: SecretRequestSender,
    /// The turn each ask names, so a turn that ended takes no secret.
    secrets: crate::session_environment::SecretsView,
}

impl Tool for RequestSecretTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: TOOL_NAME.into(),
            description:
                "Ask the user to type a secret you need, such as an API key or token, into \
                          a masked prompt. You never see the value: the commands you run get it as \
                          the environment variable `name` for the rest of this turn, and output \
                          that contains it shows [secret NAME]. Refer to it as \"$NAME\" in \
                          commands. To keep it past this turn, pipe it to a store before the turn \
                          ends, e.g. `printf %s \"$EXA_KEY\" | rho mcp secret set <server> <NAME>` \
                          for an MCP server, or a CLI's own login that reads stdin; never write it \
                          to a file you will read back. Never ask the user to paste a secret into \
                          the conversation."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "The environment variable commands read it as: ASCII letters, digits and _, e.g. EXA_API_KEY"
                    },
                    "reason": {
                        "type": "string",
                        "description": "One short line for the user: what the secret is for and where to get it"
                    },
                },
                "required": ["name"],
                "additionalProperties": false,
            }),
        }
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([])
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let call_id = invocation.id().clone();
            let Arguments { name, reason } = serde_json::from_value(invocation.into_arguments())
                .map_err(|error| invalid(error.to_string()))?;
            let name = EnvName::parse(&name).map_err(|error| invalid(error.to_string()))?;
            let request = SecretRequest {
                call_id,
                reason: reason.filter(|reason| !reason.trim().is_empty()),
                target: SecretTarget::Session {
                    name: name.clone(),
                    turn: self.secrets.turn(),
                },
            };
            Ok(match ask(&self.requests, request, &context).await? {
                SecretOutcome::Given => ToolOutput::text(format!(
                    "{name} is set in the environment of the commands you run for the rest of \
                     this turn; you never see its value, and output that contains it shows \
                     [secret {name}]. To keep it past this turn, pipe it to a store now, e.g. \
                     printf %s \"${name}\" | rho mcp secret set <server> <NAME>."
                )),
                SecretOutcome::Declined => ToolOutput::text(format!(
                    "the user declined to give {name}, or their client cannot ask for secrets; \
                     do not ask them to paste it into the conversation"
                )),
            })
        })
    }
}

pub(crate) fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::new(ToolErrorKind::InvalidArguments, message.into())
}

pub(crate) fn execution(message: impl Into<String>) -> ToolError {
    ToolError::new(ToolErrorKind::Execution, message.into())
}

/// The `request_secret` tool, called through `codemode`, for a host that
/// shows a masked prompt and gives what the person types to the session.
pub(crate) fn bundle(
    requests: SecretRequestSender,
    secrets: crate::session_environment::SecretsView,
) -> StaticToolBundle {
    StaticToolBundle::script_only(
        vec![Arc::new(RequestSecretTool { requests, secrets })],
        "`request_secret`: ask the user for a secret, such as an API key; your commands get it as an environment variable whose value you never see",
    )
}
