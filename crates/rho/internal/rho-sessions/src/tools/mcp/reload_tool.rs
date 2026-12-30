//! The `mcp_reload` tool: reconciles the session's MCP servers with the
//! config file as it is now, so a server the agent just configured, or one
//! whose secret was just stored, starts without a new session.
//!
//! It asks no approval of its own. It starts what config names, as opening a
//! session does; the edit to config that names a server is what a
//! permission mode gates.

use std::sync::Arc;

use rho_sdk::{
    model::ToolSpec,
    tool::{
        Tool, ToolContext, ToolError, ToolErrorKind, ToolFuture, ToolInvocation, ToolOutput,
        ToolSecurity,
    },
};
use serde_json::json;

use super::{McpHost, McpReloadChanges, McpServerStatus, McpSessionReport};
use crate::tools::{
    code_mode::ContextExposure, request_secret::SessionSecretAsks, sdk_registry::ToolBundle,
};

pub(crate) const TOOL_NAME: &str = "mcp_reload";

struct McpReloadTool {
    host: McpHost,
    /// Whether the session has `request_secret`, which decides how a
    /// server waiting for a secret gets it.
    secret_asks: SessionSecretAsks,
}

impl Tool for McpReloadTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: TOOL_NAME.into(),
            description: "Reload this session's MCP servers from the config file as it is now, \
                          after you add, edit, enable, or disable a server, or after the user \
                          stores a secret one needs. Servers whose config, variables, and \
                          secrets are unchanged keep running; the rest start, restart, or stop. \
                          Returns what it did and each started server's status or error. A \
                          started server's tools become callable from the session's next turn, \
                          not this one."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false,
            }),
        }
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([])
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let (changes, report) = self
                .host
                .reload_from_config()
                .await
                .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
            Ok(ToolOutput::text(reloaded_text(
                &changes,
                &report,
                self.secret_asks,
            )))
        })
    }
}

/// What the model reads: the servers that changed, each started one's
/// outcome, and when their tools arrive.
fn reloaded_text(
    changes: &McpReloadChanges,
    report: &McpSessionReport,
    secret_asks: SessionSecretAsks,
) -> String {
    let McpReloadChanges {
        kept,
        started,
        stopped,
    } = changes;
    if started.is_empty() && stopped.is_empty() {
        return if kept.is_empty() {
            "no MCP servers are configured".to_owned()
        } else {
            format!("nothing changed; kept {}", kept.join(", "))
        };
    }
    let mut lines = Vec::new();
    for identity in started {
        lines.push(match report.find(identity) {
            Some(server) => started_line(identity, server),
            None => format!("- {identity}: started"),
        });
    }
    if !stopped.is_empty() {
        lines.push(format!("stopped: {}", stopped.join(", ")));
    }
    if !kept.is_empty() {
        lines.push(format!("kept: {}", kept.join(", ")));
    }
    if started.iter().any(|identity| {
        report
            .find(identity)
            .is_some_and(|server| server.status() == McpServerStatus::Connected)
    }) {
        lines.push(
            "The started servers' tools are callable through codemode from the session's next \
             turn; find them with tool_search then."
                .to_owned(),
        );
    }
    if started.iter().any(|identity| {
        report
            .find(identity)
            .is_some_and(|server| server.status() == McpServerStatus::NeedsSecret)
    }) {
        lines.push(
            match secret_asks {
                SessionSecretAsks::Available => {
                    "A server that needs a secret starts once it is stored: ask the user for it \
                     with request_secret (call it through codemode) as any variable VAR, giving \
                     a reason that names the server and says the value will be stored for it; in \
                     the same turn, store it under the server's secret name with \
                     `printf %s \"$VAR\" | rho mcp secret set <server> <NAME>`; then call \
                     mcp_reload again."
                }
                SessionSecretAsks::Unavailable => {
                    "A server that needs a secret starts once it is stored: have the user run \
                     `rho mcp secret set <server> <NAME>`, then call mcp_reload again."
                }
            }
            .to_owned(),
        );
    }
    if started.iter().any(|identity| {
        report
            .find(identity)
            .is_some_and(|server| server.status() == McpServerStatus::NeedsLogin)
    }) {
        lines.push(
            "A server that needs a sign-in starts once the user signs in to it in their browser, \
             which only they can start, as the server's error says; then call mcp_reload again."
                .to_owned(),
        );
    }
    lines.join("\n")
}

fn started_line(identity: &str, server: &super::McpServerReport) -> String {
    let status = server.status();
    match (status, server.error()) {
        (McpServerStatus::Connected, _) => {
            format!("- {identity}: connected, {} tools", server.tool_count())
        }
        (_, Some(error)) => format!("- {identity}: {}: {error}", status.as_str()),
        (_, None) => format!("- {identity}: {}", status.as_str()),
    }
}

/// The `mcp_reload` tool, called through `codemode`: reloading is rare, so
/// it costs no context until an agent configures a server.
pub(crate) struct McpReloadBundle {
    tools: Vec<Arc<dyn Tool>>,
}

impl McpReloadBundle {
    pub(crate) fn new(host: McpHost, secret_asks: SessionSecretAsks) -> Self {
        Self {
            tools: vec![Arc::new(McpReloadTool { host, secret_asks })],
        }
    }
}

impl ToolBundle for McpReloadBundle {
    fn tools(&self) -> &[Arc<dyn Tool>] {
        &self.tools
    }

    fn context_exposure(&self) -> ContextExposure {
        ContextExposure::Hidden
    }
}
