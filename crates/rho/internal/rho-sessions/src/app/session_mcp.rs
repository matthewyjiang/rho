//! The session's MCP inventory, as the daemon reports it to its clients.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use rho_protocol::{
    McpToolInfo, SessionMcpCatalog, SessionMcpInventoryAnswer, SessionMcpMode, SessionMcpPrompt,
    SessionMcpPromptArgument, SessionMcpResource, SessionMcpServer, SessionMcpServerAnswer,
    SessionMcpStatus,
};

use crate::config::mcp::McpConfig;
use crate::tools::mcp::McpCompletionSupport;
use crate::tools::mcp::{McpCatalog, McpLoadMode, McpServerStatus, McpSessionReport};
use crate::tools::sdk_registry::AppToolSet;

use super::{session_runtime::SessionRuntime, tool_sources::DeferredToolSources};

/// Handles to a session's inventory, readable while its runtime runs a turn.
/// Catalog and live server facts remain shared with MCP maintenance tasks.
#[derive(Clone)]
pub struct SessionMcp {
    report: McpSessionReport,
    catalog: McpCatalog,
    config_path: PathBuf,
    /// The servers the session's client brought, which may replace one of
    /// the user's of the same name.
    from_client: BTreeSet<String>,
    /// Reads `true` once the session's deferred tool sources loaded;
    /// `None` when it deferred none, or runs with them.
    tool_sources: Option<tokio::sync::watch::Receiver<bool>>,
}

impl SessionMcp {
    pub fn of(runtime: &SessionRuntime) -> Self {
        Self {
            report: runtime.tools().mcp_report().clone(),
            catalog: runtime.tools().mcp_catalog().clone(),
            config_path: runtime.config_path().to_path_buf(),
            from_client: runtime.host_mcp_servers(),
            tool_sources: runtime.tool_sources_progress(),
        }
    }

    /// The inventory of a session an agent of another runtime runs, which
    /// Rho serves `tools` under the config at `config_path`; `loading` its
    /// tool sources, until they attach. The servers' prompts and resources
    /// stay out: only Rho's loop puts them in a prompt.
    pub fn served(
        tools: &AppToolSet,
        config_path: PathBuf,
        loading: Option<&DeferredToolSources>,
    ) -> Self {
        Self {
            report: tools.mcp_report().clone(),
            tool_sources: loading.map(DeferredToolSources::progress),
            ..Self::none(config_path)
        }
    }

    /// The inventory of a session no MCP servers of Rho's reach, under the
    /// config at `config_path`.
    pub fn none(config_path: PathBuf) -> Self {
        Self {
            report: McpSessionReport::default(),
            catalog: McpCatalog::default(),
            config_path,
            from_client: BTreeSet::new(),
            tool_sources: None,
        }
    }

    /// Whether the server `identity` was found needing a sign-in.
    pub fn needs_login(&self, identity: &str) -> bool {
        self.report.servers.iter().any(|server| {
            server.identity == identity && server.status() == McpServerStatus::NeedsLogin
        })
    }

    /// The inventory now, its tools marked as `config`, the user's as it is
    /// now, says.
    pub fn snapshot(&self, config: &McpConfig) -> SessionMcpInventoryAnswer {
        let mut inventory = session_mcp_inventory(&self.report, &self.catalog, &self.config_path);
        inventory.tool_sources_loading = self
            .tool_sources
            .as_ref()
            .is_some_and(|loaded| !*loaded.borrow());
        for (answer, server) in inventory.servers.iter_mut().zip(&self.report.servers) {
            if server.status() != McpServerStatus::Connected {
                continue;
            }
            let filter = config
                .servers
                .get(&server.identity)
                .filter(|_| !self.from_client.contains(&server.identity))
                .map(|configured| &configured.tools);
            let hints = server.live().read_only_hints;
            let tools = server.tools().iter().map(|tool| {
                let hint = hints.get(&tool.remote_name).copied();
                McpToolInfo::new(
                    &tool.remote_name,
                    /*read_only*/ filter.map(|filter| filter.only_reads(&tool.remote_name)),
                    /*read_only_hint*/ hint.unwrap_or(tool.read_only_hint),
                )
            });
            answer.tools = Some(tools.collect());
        }
        inventory
    }

    /// The session's connected servers, to fetch from: a resource to read,
    /// or values for a prompt argument.
    pub fn servers(&self) -> &McpCatalog {
        &self.catalog
    }

    /// What those servers offer now, as a client's composer lists it.
    pub fn offered(&self) -> SessionMcpCatalog {
        SessionMcpCatalog {
            prompts: self
                .catalog
                .prompts()
                .into_iter()
                .map(|prompt| SessionMcpPrompt {
                    completes_arguments: match self.catalog.completion_support(&prompt.server) {
                        McpCompletionSupport::Declared => true,
                        McpCompletionSupport::Absent => false,
                    },
                    server: prompt.server,
                    name: prompt.name,
                    title: prompt.title,
                    description: prompt.description,
                    arguments: prompt
                        .arguments
                        .into_iter()
                        .map(|argument| SessionMcpPromptArgument {
                            name: argument.name,
                            description: argument.description,
                            required: argument.required,
                        })
                        .collect(),
                })
                .collect(),
            resources: self
                .catalog
                .resources()
                .into_iter()
                .map(|resource| SessionMcpResource {
                    server: resource.server,
                    uri: resource.uri,
                    name: resource.name,
                    title: resource.title,
                    description: resource.description,
                    mime_type: resource.mime_type,
                    templated: resource.templated,
                })
                .collect(),
        }
    }
}

/// Build the inventory, including live catalog details.
/// `tool_sources_loading` is the daemon's to set (see
/// `SessionMcp::snapshot`).
pub(crate) fn session_mcp_inventory(
    report: &McpSessionReport,
    catalog: &McpCatalog,
    config_path: &Path,
) -> SessionMcpInventoryAnswer {
    let prompts = catalog.prompts();
    let resources = catalog.resources();
    SessionMcpInventoryAnswer::new(
        config_path.to_path_buf(),
        match report.mode {
            McpLoadMode::Native => SessionMcpMode::Native,
            McpLoadMode::UnsupportedAgent => SessionMcpMode::UnsupportedAgent,
            McpLoadMode::ToolsDisabled => SessionMcpMode::ToolsDisabled,
        },
        report
            .servers
            .iter()
            .map(|server| {
                let mut detail = server.detail_text();
                let prompts: Vec<_> = prompts
                    .iter()
                    .filter(|prompt| prompt.server == server.identity)
                    .map(|prompt| format!("/{}", prompt.command_name()))
                    .collect();
                let resources = resources
                    .iter()
                    .filter(|resource| resource.server == server.identity)
                    .count();
                if !prompts.is_empty() {
                    detail.push_str(&format!(
                        "\n{} prompt(s): {}",
                        prompts.len(),
                        prompts.join(", ")
                    ));
                }
                if resources > 0 {
                    detail.push_str(&format!("\n{resources} resource(s), available with @"));
                }
                let row = SessionMcpServer {
                    identity: server.identity.clone(),
                    enabled: server.enabled(),
                    status: match server.status() {
                        McpServerStatus::Connected => SessionMcpStatus::Connected,
                        McpServerStatus::Connecting => SessionMcpStatus::Connecting,
                        McpServerStatus::Disabled => SessionMcpStatus::Disabled,
                        McpServerStatus::InvalidConfig => SessionMcpStatus::InvalidConfig,
                        McpServerStatus::Failed => SessionMcpStatus::Failed,
                        McpServerStatus::TimedOut => SessionMcpStatus::TimedOut,
                        McpServerStatus::NotLoaded => SessionMcpStatus::NotLoaded,
                        McpServerStatus::NeedsSecret => SessionMcpStatus::NeedsSecret,
                        McpServerStatus::NeedsLogin => SessionMcpStatus::NeedsLogin,
                    },
                    tool_count: server.tool_count() as u64,
                    detail,
                    error: server
                        .error()
                        .filter(|error| !error.is_empty())
                        .map(str::to_owned),
                };
                SessionMcpServerAnswer::new(row, server.missing_secrets().to_vec())
            })
            .collect(),
        /*tool_sources_loading*/ false,
    )
}
