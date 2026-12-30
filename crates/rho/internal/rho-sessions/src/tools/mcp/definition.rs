//! What Rho derives from one remote tool's declaration.
//!
//! A server describes a tool with a name, description, input schema, an
//! optional output schema, and optional annotations. Rho turns that into the
//! spec the model sees, the result contract a call is checked against, and the
//! presentation facts a tool card shows.
//!
//! Annotations are hints from a server Rho does not control, so they never
//! relax a permission or an approval. They change what the user is told and
//! what the model is told, and nothing else.

use rho_sdk::{
    model::ToolSpec,
    tool::{ToolError, ToolMetadata},
};
use rmcp::model::{Tool as RemoteTool, ToolAnnotations};

use super::{exported_name::namespaced_tool_name, result::ResultExpectation};
use crate::config::mcp::McpTransport;

/// Everything one exported MCP tool derives from its current declaration.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct McpToolDefinition {
    pub(super) spec: ToolSpec,
    pub(super) expectation: ResultExpectation,
    pub(super) presentation: McpToolPresentation,
    /// Whether the server says the tool only reads, when it says.
    pub(super) read_only_hint: Option<bool>,
}

/// Card-facing facts a server's annotations imply.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct McpToolPresentation {
    /// Server-supplied cautions, shown as-is and attributed to the server.
    notices: Vec<String>,
}

impl McpToolDefinition {
    pub(super) fn from_remote(
        identity: &str,
        remote_name: &str,
        remote: &RemoteTool,
    ) -> Result<Self, ToolError> {
        let expectation = ResultExpectation::from_schema(
            remote
                .output_schema
                .as_ref()
                .map(|schema| serde_json::Value::Object((**schema).clone())),
        )?;
        let annotations = remote.annotations.as_ref();
        let description = remote
            .description
            .as_deref()
            .unwrap_or("No description supplied by the MCP server");
        let title = annotations
            .and_then(|annotations| annotations.title.as_deref())
            .or(remote.title.as_deref());
        let name = namespaced_tool_name(identity, remote_name);
        // `tool_search` ranks the name first, but a capped name may have lost
        // the remote name and an escaped one (`files.read`) only spells it in
        // hex, so the description carries it instead.
        let source = if !name.ends_with(&format!("__{remote_name}")) {
            format!("MCP server `{identity}` tool `{remote_name}`")
        } else {
            format!("MCP server `{identity}`")
        };
        let mut description = match title {
            Some(title) => format!("{source}, {title}: {description}"),
            None => format!("{source}: {description}"),
        };
        for hint in behavior_hints(annotations) {
            description.push_str(&format!("\nServer hint: {hint}."));
        }
        Ok(Self {
            spec: ToolSpec {
                name,
                description,
                input_schema: serde_json::Value::Object((*remote.input_schema).clone()),
            },
            expectation,
            presentation: McpToolPresentation {
                notices: behavior_hints(annotations)
                    .into_iter()
                    .map(|hint| format!("Server hint: {hint}"))
                    .collect(),
            },
            read_only_hint: annotations.and_then(|annotations| annotations.read_only_hint),
        })
    }
}

impl McpToolPresentation {
    /// Build the metadata for one call.
    ///
    /// It names no operation: Rho knows how it reaches the server, not what
    /// the tool does there, and a client would say "Ran 1 command" of it.
    pub(super) fn metadata(&self, transport: &McpTransport) -> ToolMetadata {
        let mut metadata = match transport {
            McpTransport::Stdio { command, args, .. } => {
                ToolMetadata::new().command_summary(format!("{command} ({} arguments)", args.len()))
            }
            McpTransport::StreamableHttp { url, .. } => ToolMetadata::new().url(url.clone()),
        };
        for notice in &self.notices {
            metadata = metadata.presentation_notice(notice.clone());
        }
        metadata
    }
}

/// The annotation hints worth repeating. Absent hints say nothing, and the
/// defaults in the spec are already what a reader assumes, so only the
/// meaningful settings are reported.
fn behavior_hints(annotations: Option<&ToolAnnotations>) -> Vec<&'static str> {
    let Some(annotations) = annotations else {
        return Vec::new();
    };
    let read_only = annotations.read_only_hint.unwrap_or(false);
    let mut hints = Vec::new();
    if read_only {
        hints.push("this tool only reads");
    } else if annotations.destructive_hint.unwrap_or(false) {
        hints.push("this tool may make destructive changes");
    }
    if annotations.open_world_hint.unwrap_or(false) {
        hints.push("this tool reaches systems outside this machine");
    }
    hints
}

#[cfg(test)]
#[path = "definition_tests.rs"]
mod tests;
