//! Native Model Context Protocol client.
//!
//! Configuration is the trust boundary: enabling a server is permission to
//! start it, discover its tools, and expose them for the session. Everything
//! below is per-session mechanics on top of that decision.

use std::{
    collections::{BTreeMap, HashSet},
    future::Future,
    pin::Pin,
    sync::Arc,
};

use rho_sdk::tool::Tool;

use super::{code_mode::ContextExposure, sdk_registry::ToolBundle};
use crate::session_environment::SessionEnvironment;
use config::{McpConfig, McpServerConfig};

pub(crate) mod bearer_client;
pub(crate) mod catalog;
pub(crate) mod client;
pub(crate) mod config;
pub(crate) mod definition;
pub(crate) mod display;
pub(crate) mod elicitation;
pub(crate) mod elicitation_form;
pub(crate) mod exported_name;
mod http_client;
pub(crate) mod inflight;
pub(crate) mod oauth;
pub(crate) mod progress;
pub(crate) mod prompt_command;
pub(crate) mod report;
pub(crate) mod result;
pub(crate) mod roots;
pub(crate) mod secrets;
pub(crate) mod session;
mod tool;
pub(crate) mod validate;

pub(crate) use catalog::{
    McpCatalog, McpCatalogError, McpCompletionSupport, McpResource, McpResourceContent,
};
pub(crate) use elicitation::McpElicitationSupport;
pub(crate) use oauth::McpAuthorizationMode;
pub(crate) use report::{
    McpLoadMode, McpServerReport, McpServerStatus, McpSessionReport, McpSessionSummary,
    McpToolReport, McpTransportSummary,
};
pub(crate) use roots::McpRoots;
pub(crate) use validate::{
    parse_remote_url, parse_remote_url_with, validate_environment_header_names, validate_identity,
    validate_literal_headers, validate_oauth_client, validate_secret_header_names,
    validate_secret_name, validate_stdio_environment, McpHttpSecurity,
};

use session::{ConnectResult, ConnectedServer, McpSession, SessionMaintenance};
use tool::{McpTool, McpToolSlot};

/// Whether this session should connect MCP servers or only inventory config.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum McpSessionPlan {
    /// Native runtime with tools: connect enabled servers.
    Connect,
    /// Emit config inventory without starting transports.
    Inventory(McpLoadMode),
}

/// Session-scoped inputs every connected server shares.
///
/// The two server-to-client services default to off, so a caller that cannot
/// serve them, such as the `rho mcp` inventory pass, gets the safe shape without
/// saying anything. Every caller names the session environment servers start
/// in, so none falls back to this process's by omission (#1659).
#[derive(Clone)]
pub(crate) struct McpSessionOptions {
    pub(crate) max_output_bytes: usize,
    /// Filesystem roots advertised through `roots/list`.
    pub(crate) roots: McpRoots,
    /// Whether a server that needs OAuth may open a browser login.
    pub(crate) authorization: McpAuthorizationMode,
    services: session::McpSessionServices,
    /// The session's environment: servers start in, and read `env_from_env`
    /// and `headers_from_env` from, the one current when they connect, and
    /// each tool call sends the caller context current when it runs.
    environment: SessionEnvironment,
    /// Where servers' `env_from_secret` and `headers_from_secret` values are
    /// stored ([`secrets`]): this process's own store, whatever store the
    /// session's client chose.
    secrets: Arc<dyn rho_providers::credentials::CredentialStore>,
}

impl std::fmt::Debug for McpSessionOptions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpSessionOptions")
            .field("max_output_bytes", &self.max_output_bytes)
            .field("roots", &self.roots)
            .field("authorization", &self.authorization)
            .field("services", &self.services)
            .field("environment", &self.environment)
            .finish_non_exhaustive()
    }
}

impl McpSessionOptions {
    /// Options for servers of a session whose environment is `environment`:
    /// a session's, or this process's for a caller without one.
    pub(crate) fn new(
        max_output_bytes: usize,
        roots: McpRoots,
        authorization: McpAuthorizationMode,
        environment: SessionEnvironment,
    ) -> Self {
        Self {
            max_output_bytes: max_output_bytes.max(1),
            roots,
            authorization,
            services: session::McpSessionServices {
                elicitation: McpElicitationSupport::Unavailable,
            },
            environment,
            secrets: Arc::new(crate::credential_store::UntrackedCredentialStore),
        }
    }

    /// Read stored secrets from `store` instead of this process's own.
    pub(crate) fn with_secret_store(
        mut self,
        store: Arc<dyn rho_providers::credentials::CredentialStore>,
    ) -> Self {
        self.secrets = store;
        self
    }

    /// Declare that this run can put a server's question in front of a person.
    pub(crate) fn with_elicitation(mut self, support: McpElicitationSupport) -> Self {
        self.services.elicitation = support;
        self
    }
}

pub(crate) struct McpConnectOutcome {
    pub(crate) report: McpSessionReport,
    pub(crate) bundle: Option<McpBundle>,
    /// Prompts and resources the interactive host can offer. Empty unless
    /// servers connected and declared them.
    pub(crate) catalog: McpCatalog,
}

impl McpConnectOutcome {
    /// Run the session plan against config: connect or inventory-only.
    pub(crate) async fn run(
        plan: McpSessionPlan,
        config: &McpConfig,
        options: McpSessionOptions,
    ) -> Self {
        match plan {
            McpSessionPlan::Connect => McpBundle::connect(config, options).await,
            McpSessionPlan::Inventory(mode) => Self {
                report: McpSessionReport::from_config_unloaded(config, mode),
                bundle: None,
                catalog: McpCatalog::default(),
            },
        }
    }
}

pub(crate) struct McpBundle {
    tools: Vec<Arc<dyn Tool>>,
    /// Taken once during shutdown; tools hold independent peer handles.
    sessions: tokio::sync::Mutex<Vec<McpSession>>,
    /// Per-session maintenance tasks, aborted before the sessions close so a
    /// refresh cannot race teardown.
    maintenance: tokio::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl McpBundle {
    /// Connect enabled servers in parallel and discover their tools. Always
    /// returns a structured inventory. The no-enabled-server path exits before
    /// allocating a transport, client, task, or bundle.
    pub(crate) async fn connect(
        config: &McpConfig,
        options: McpSessionOptions,
    ) -> McpConnectOutcome {
        let mut servers = Vec::with_capacity(config.servers.len() + config.invalid_servers.len());

        for invalid in &config.invalid_servers {
            tracing::warn!(
                server = %invalid.identity,
                error = %invalid.error,
                "ignoring invalid MCP server configuration"
            );
            servers.push(McpServerReport::invalid(
                invalid.identity.clone(),
                invalid.error.clone(),
            ));
        }

        for (identity, server) in &config.servers {
            if !server.enabled {
                servers.push(McpServerReport::disabled(identity.clone(), server));
            }
        }

        if !config.has_enabled_servers() {
            servers.sort_by(|left, right| left.identity.cmp(&right.identity));
            return McpConnectOutcome {
                report: McpSessionReport {
                    mode: McpLoadMode::Native,
                    servers,
                },
                bundle: None,
                catalog: McpCatalog::default(),
            };
        }

        #[cfg(test)]
        MCP_RUNTIME_CONSTRUCTIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

        let connect_jobs = config
            .servers
            .iter()
            .filter(|(_, server)| server.enabled)
            .map(|(identity, server)| {
                let identity = identity.clone();
                let server = server.clone();
                let options = &options;
                async move {
                    let transport = McpTransportSummary::from_server(&server);
                    let result = session::connect_server_bounded(&identity, &server, options).await;
                    (identity, server, transport, result)
                }
            });
        // BTreeMap iteration order is preserved by join_all input order.
        let connect_results = futures_util::future::join_all(connect_jobs).await;

        let mut bundle = McpBundleBuilder::new(options.max_output_bytes, &options.environment);
        for (identity, server, transport, result) in connect_results {
            let connected = match result {
                ConnectResult::Ready(connected) => connected,
                ConnectResult::Failed { error } => {
                    tracing::warn!(server = %identity, error = %error, "MCP server failed to initialize");
                    servers.push(McpServerReport::failed(
                        identity,
                        transport,
                        error.to_string(),
                    ));
                    continue;
                }
                ConnectResult::NeedsSecrets { names } => {
                    tracing::warn!(server = %identity, missing = ?names, "MCP server needs stored secrets");
                    servers.push(McpServerReport::needs_secrets(identity, transport, &names));
                    continue;
                }
                ConnectResult::TimedOut => {
                    tracing::warn!(
                        server = %identity,
                        limit_seconds = session::MCP_SERVER_STARTUP_BUDGET.as_secs(),
                        "MCP server exceeded its startup budget"
                    );
                    servers.push(McpServerReport::timed_out(
                        identity,
                        transport,
                        session::MCP_SERVER_STARTUP_BUDGET.as_secs(),
                    ));
                    continue;
                }
            };
            servers.push(
                bundle
                    .register(identity, server, transport, *connected)
                    .await,
            );
        }

        servers.sort_by(|left, right| left.identity.cmp(&right.identity));
        let catalog = bundle.catalog.clone();
        McpConnectOutcome {
            report: McpSessionReport {
                mode: McpLoadMode::Native,
                servers,
            },
            bundle: bundle.build(),
            catalog,
        }
    }

    /// Close live MCP sessions. Used by CLI inspect after printing inventory.
    pub(crate) async fn close(&self) {
        for task in std::mem::take(&mut *self.maintenance.lock().await) {
            task.abort();
        }
        let sessions = {
            let mut guard = self.sessions.lock().await;
            std::mem::take(&mut *guard)
        };
        let close_jobs = sessions.into_iter().map(session::close_session);
        futures_util::future::join_all(close_jobs).await;
    }
}

impl ToolBundle for McpBundle {
    fn tools(&self) -> &[Arc<dyn Tool>] {
        &self.tools
    }

    /// Servers can export hundreds of tools, so none cost context until
    /// `tool_search` loads them.
    fn context_exposure(&self) -> ContextExposure {
        ContextExposure::Hidden
    }

    fn shutdown(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.close())
    }
}

/// Accumulates exported tools, sessions, and maintenance tasks while servers
/// finish connecting, so `connect` stays a readable pass over the results.
struct McpBundleBuilder {
    max_output_bytes: usize,
    environment: SessionEnvironment,
    tools: Vec<Arc<dyn Tool>>,
    sessions: Vec<McpSession>,
    maintenance: Vec<tokio::task::JoinHandle<()>>,
    registered_names: HashSet<String>,
    catalog: McpCatalog,
}

impl McpBundleBuilder {
    fn new(max_output_bytes: usize, environment: &SessionEnvironment) -> Self {
        Self {
            max_output_bytes,
            environment: environment.clone(),
            tools: Vec::new(),
            sessions: Vec::new(),
            maintenance: Vec::new(),
            registered_names: HashSet::new(),
            catalog: McpCatalog::default(),
        }
    }

    async fn register(
        &mut self,
        identity: String,
        server: McpServerConfig,
        transport: McpTransportSummary,
        connected: ConnectedServer,
    ) -> McpServerReport {
        let ConnectedServer {
            session,
            discovered,
            instructions,
            progress,
            calls,
            events,
            offers,
        } = connected;
        let mut exported = Vec::new();
        let mut slots = BTreeMap::new();
        let filtered_out_count = discovered.filtered_out_count;
        let mut collision_skipped_count = 0usize;
        for (remote_name, definition) in discovered.definitions {
            let name = definition.spec.name.clone();
            if !self.registered_names.insert(name.clone()) {
                tracing::warn!(server = %identity, tool = %remote_name, exported = %name, "MCP tool name collision; ignoring tool");
                collision_skipped_count += 1;
                continue;
            }
            let slot = Arc::new(McpToolSlot::new(definition));
            slots.insert(remote_name.clone(), Arc::clone(&slot));
            self.tools.push(Arc::new(McpTool {
                slot,
                identity: identity.clone(),
                remote_name: remote_name.clone(),
                peer: session.peer().clone(),
                progress: progress.clone(),
                calls: calls.clone(),
                transport: server.transport.clone(),
                max_output_bytes: self.max_output_bytes,
                environment: self.environment.clone(),
            }));
            exported.push(McpToolReport {
                remote_name,
                exported_name: name,
            });
        }

        let catalog = self
            .catalog
            .register(identity.clone(), session.peer().clone(), offers);
        // Prompts and resources are listed before the session goes live, so the
        // first `/` or `@` a user types already matches.
        session::list_offers(&catalog, offers).await;
        let live = report::McpLiveServerState::default();
        self.maintenance
            .push(tokio::spawn(session::maintain_session(
                SessionMaintenance {
                    identity: identity.clone(),
                    peer: session.peer().clone(),
                    server,
                    slots,
                    live: live.clone(),
                    events,
                    catalog,
                    offers,
                },
            )));
        self.sessions.push(session);
        McpServerReport::connected(report::ConnectedServerReport {
            identity,
            transport,
            tools: exported,
            instructions,
            live,
            filtered_out_count,
            collision_skipped_count,
        })
    }

    fn build(self) -> Option<McpBundle> {
        if self.sessions.is_empty() {
            return None;
        }
        Some(McpBundle {
            tools: self.tools,
            sessions: tokio::sync::Mutex::new(self.sessions),
            maintenance: tokio::sync::Mutex::new(self.maintenance),
        })
    }
}

#[cfg(test)]
static MCP_RUNTIME_CONSTRUCTIONS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
