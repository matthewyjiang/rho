//! The `mcp_request_secret` tool: asks the user to type a secret an MCP
//! server in config reads, for the daemon to store where
//! `rho mcp secret set` would (#2103).
//!
//! The value never reaches the tool. The host shows the ask masked, stores
//! what the user types itself, and answers only whether it stored it, so
//! the secret stays out of the model's context, the transcript, and hooks.
//! It asks only for a name the server's `env_from_secret` or
//! `headers_from_secret` lists, so the ask always names a real slot.

use std::sync::Arc;

use rho_sdk::{
    model::ToolSpec,
    tool::{Tool, ToolContext, ToolError, ToolFuture, ToolInvocation, ToolOutput, ToolSecurity},
};
use serde::Deserialize;
use serde_json::json;

use super::{config::McpTransport, validate_identity, validate_secret_name, McpHost};
use crate::tools::{
    code_mode::ContextExposure,
    request_secret::{
        ask, execution, invalid, SecretOutcome, SecretRequest, SecretRequestSender, SecretTarget,
    },
    sdk_registry::ToolBundle,
};

pub(crate) const TOOL_NAME: &str = "mcp_request_secret";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    server: String,
    name: String,
    #[serde(default)]
    reason: Option<String>,
}

struct McpSecretTool {
    host: McpHost,
    requests: SecretRequestSender,
}

impl Tool for McpSecretTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: TOOL_NAME.into(),
            description: "Ask the user to type a secret, such as an API key, that an MCP server \
                          in config reads. `name` must be listed in the server's \
                          `env_from_secret` (stdio) or `headers_from_secret` (HTTP); add it \
                          there first. The user types it into a masked prompt and Rho stores it \
                          in its credential store; you never see the value. Never ask the user \
                          to paste a secret into the conversation. Once stored, call mcp_reload \
                          to start the server with it."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "server": {"type": "string", "description": "The server's id in [mcp.servers]"},
                    "name": {"type": "string", "description": "The variable or header the server reads it as"},
                    "reason": {"type": "string", "description": "One short line for the user: what the secret is and where to get it"},
                },
                "required": ["server", "name"],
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
            let Arguments {
                server,
                name,
                reason,
            } = serde_json::from_value(invocation.into_arguments())
                .map_err(|error| invalid(error.to_string()))?;
            validate_identity(&server)
                .and_then(|()| validate_secret_name(&name))
                .map_err(|error| invalid(format!("{error:#}")))?;
            let destination = self.destination(&server, &name)?;
            let request = SecretRequest {
                call_id,
                reason: reason.filter(|reason| !reason.trim().is_empty()),
                target: SecretTarget::McpServer {
                    server: server.clone(),
                    name: name.clone(),
                    destination,
                },
            };
            let outcome = ask(&self.requests, request, &context).await?;
            match outcome {
                SecretOutcome::Given => Ok(ToolOutput::text(format!(
                    "stored {name} for {server}; call mcp_reload to start the server with it"
                ))),
                SecretOutcome::Declined => Ok(ToolOutput::text(format!(
                    "the user declined to give {name} for {server}, or their client cannot ask \
                     for secrets; they can store it with `rho mcp secret set {server} {name}`"
                ))),
            }
        })
    }
}

impl McpSecretTool {
    /// Where `server`'s secret `name` goes, as config names the server now,
    /// as a reload would read it; fails unless config gives `server` a
    /// stored secret `name`.
    fn destination(
        &self,
        server: &str,
        name: &str,
    ) -> Result<rho_protocol::SecretDestination, ToolError> {
        let servers = self
            .host
            .configured_servers()
            .map_err(|error| execution(error.to_string()))?;
        let Some(config) = servers.servers.get(server) else {
            return Err(invalid(format!(
                "no MCP server `{server}` is configured; add [mcp.servers.{server}] first"
            )));
        };
        if !config
            .transport
            .secret_names()
            .iter()
            .any(|listed| listed == name)
        {
            return Err(invalid(format!(
                "server `{server}` reads no stored secret `{name}`; list it in env_from_secret \
                 (stdio) or headers_from_secret (HTTP) first"
            )));
        }
        Ok(match &config.transport {
            McpTransport::Stdio { command, args, .. } => rho_protocol::SecretDestination::Process {
                command: command.clone(),
                args: args.clone(),
            },
            McpTransport::StreamableHttp { url, .. } => {
                rho_protocol::SecretDestination::Http { url: url.clone() }
            }
        })
    }
}

/// The `mcp_request_secret` tool, called through `codemode`, for a host
/// that can show a masked prompt and store what the user types.
pub(crate) struct McpSecretBundle {
    tools: Vec<Arc<dyn Tool>>,
}

impl McpSecretBundle {
    pub(crate) fn new(host: McpHost, requests: SecretRequestSender) -> Self {
        Self {
            tools: vec![Arc::new(McpSecretTool { host, requests })],
        }
    }
}

impl ToolBundle for McpSecretBundle {
    fn tools(&self) -> &[Arc<dyn Tool>] {
        &self.tools
    }

    fn context_exposure(&self) -> ContextExposure {
        ContextExposure::Hidden
    }
}
