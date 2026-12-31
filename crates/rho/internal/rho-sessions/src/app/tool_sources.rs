//! The external tools a session loads beside its own: the MCP servers of
//! the user's config and Agent Plugins, and the OpenAPI sources. A session
//! of rho's loop loads them as it is assembled (`tools_prompt`), and one an
//! agent of another runtime runs loads them into the tool set it is served
//! ([`AppToolSet::load_tool_sources`]). Either reaches them only through
//! `codemode`.

use std::path::Path;

use tracing::Instrument;

use crate::{
    config::{mcp::McpConfig, Config},
    session_environment::SessionEnvironment,
    tools::{
        mcp::{
            McpAuthorizationMode, McpCatalog, McpConnectOutcome, McpElicitationSupport, McpRoots,
            McpSessionOptions, McpSessionPlan, McpSessionReport,
        },
        openapi::{
            bundle::{self, LoadOptions, OpenApiLoadOutcome},
            config::{OpenApiSources, SourcePlans},
        },
        sdk_registry::AppToolSet,
    },
};

/// The session whose tool sources load.
pub struct ToolSourceScope<'a> {
    pub config: &'a Config,
    pub config_path: &'a Path,
    pub cwd: &'a Path,
    /// Servers and sources take it as it is when they load (#1659); MCP tool
    /// calls send the caller context current when they run (#1765).
    pub environment: &'a SessionEnvironment,
    /// Whether an MCP server may start a browser login.
    pub authorization: McpAuthorizationMode,
    /// Whether the session can put an MCP server's question to a person.
    pub elicitation: McpElicitationSupport,
}

/// What a session's tool sources load from, settled before any starts.
pub(crate) struct ToolSourcePlan {
    mcp_plan: McpSessionPlan,
    mcp: McpConfig,
    mcp_options: McpSessionOptions,
    openapi: SourcePlans,
    openapi_options: LoadOptions,
}

impl ToolSourcePlan {
    /// The servers `mcp` names, as `mcp_plan` says, and, where they connect,
    /// the session's OpenAPI sources: MCP and OpenAPI attach together or not
    /// at all.
    pub(crate) fn new(
        scope: &ToolSourceScope<'_>,
        mcp_plan: McpSessionPlan,
        mcp: McpConfig,
    ) -> Self {
        let openapi = match mcp_plan {
            McpSessionPlan::Connect => {
                let ambient = scope.environment.current();
                OpenApiSources::discover(
                    &scope.config.openapi,
                    scope.config_path,
                    scope.cwd,
                    scope.environment.project_trust().openapi,
                )
                .plan(&|name| ambient.read(name))
            }
            McpSessionPlan::Inventory(_) => SourcePlans::default(),
        };
        Self {
            mcp_plan,
            mcp,
            mcp_options: McpSessionOptions::new(
                scope.config.max_output_bytes,
                McpRoots::for_workspace(scope.cwd),
                scope.authorization,
                scope.environment.clone(),
            )
            .with_elicitation(scope.elicitation),
            openapi,
            openapi_options: LoadOptions::new(scope.config.max_output_bytes),
        }
    }

    /// What the session connects its servers with.
    pub(crate) fn mcp_options(&self) -> &McpSessionOptions {
        &self.mcp_options
    }

    /// Whether there is nothing to load. A source that failed planning still
    /// loads, so its error is told as a failed download's is.
    pub(crate) fn is_empty(&self) -> bool {
        !self.mcp.has_enabled_servers() && self.openapi.is_empty()
    }

    /// Connects the MCP servers and loads the OpenAPI sources concurrently.
    pub(crate) async fn load(self) -> ToolSourcesOutcome {
        let (mcp, openapi) = tokio::join!(
            McpConnectOutcome::run(self.mcp_plan, &self.mcp, self.mcp_options),
            bundle::load(self.openapi, self.openapi_options),
        );
        ToolSourcesOutcome { mcp, openapi }
    }

    /// Starts loading, and gives what stands in for the outcome until then.
    pub(crate) fn defer(self) -> (ToolSourcesOutcome, DeferredToolSources) {
        let pending = self.connecting();
        let load = tokio::spawn(self.load().instrument(
            tracing::info_span!(target: "rho_coding_agent::app::tools_prompt", "startup.tool_sources"),
        ));
        (pending, DeferredToolSources::follow(load))
    }

    /// The sources before any loaded: an inventory that reads `connecting`.
    fn connecting(&self) -> ToolSourcesOutcome {
        ToolSourcesOutcome {
            mcp: McpConnectOutcome {
                report: McpSessionReport::from_config_connecting(&self.mcp),
                bundle: None,
                catalog: McpCatalog::default(),
            },
            openapi: OpenApiLoadOutcome::default(),
        }
    }
}

/// External tools loaded at session start, together so one deferred job
/// settles them and the prompt and tool list are rebuilt once.
pub(crate) struct ToolSourcesOutcome {
    pub(crate) mcp: McpConnectOutcome,
    pub(crate) openapi: OpenApiLoadOutcome,
}

/// Tool sources a session loads after it opens, as the daemon's sessions
/// do. [`Self::loaded`] says when they finished without a borrow of the
/// session, so its host can wait for them while a turn holds the session.
/// Dropping it stops the load.
pub struct DeferredToolSources {
    relay: tokio::task::JoinHandle<Result<ToolSourcesOutcome, tokio::task::JoinError>>,
    load: tokio::task::AbortHandle,
    loaded: tokio::sync::watch::Receiver<bool>,
}

impl DeferredToolSources {
    fn follow(load: tokio::task::JoinHandle<ToolSourcesOutcome>) -> Self {
        let (finished, loaded) = tokio::sync::watch::channel(false);
        let abort = load.abort_handle();
        let relay = tokio::spawn(async move {
            let outcome = load.await;
            finished.send_replace(true);
            outcome
        });
        Self {
            relay,
            load: abort,
            loaded,
        }
    }

    /// Resolves once the load finished, or was stopped.
    pub fn loaded(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let mut loaded = self.loaded.clone();
        async move {
            // An error means the relay is gone, so the load is over too.
            let _ = loaded.wait_for(|loaded| *loaded).await;
        }
    }

    pub fn is_loaded(&self) -> bool {
        *self.loaded.borrow()
    }

    /// Reads `true` once the load finished, without a borrow of the session.
    pub fn progress(&self) -> tokio::sync::watch::Receiver<bool> {
        self.loaded.clone()
    }

    /// What the load produced. Call once [`Self::is_loaded`].
    pub(crate) async fn outcome(mut self) -> Result<ToolSourcesOutcome, tokio::task::JoinError> {
        match (&mut self.relay).await {
            Ok(outcome) => outcome,
            Err(error) => Err(error),
        }
    }
}

impl Drop for DeferredToolSources {
    fn drop(&mut self) {
        self.load.abort();
        self.relay.abort();
    }
}

/// A session's deferred tool sources, until its runtime runs with them.
pub(crate) enum PendingToolSources {
    /// Still loading, or loaded and not yet attached.
    Loading(DeferredToolSources),
    /// Attached to the session's tool set, but the runtime still runs on
    /// the list it had, since rebuilding it failed. The next attach retries.
    Unbound,
}

impl AppToolSet {
    /// Starts loading the session's tool sources into a tool set served to
    /// an agent of another runtime, as rho's loop does for its own; `None`
    /// when it has none to load. [`Self::attach_tool_sources`] takes them in.
    pub fn load_tool_sources(
        &mut self,
        scope: &ToolSourceScope<'_>,
    ) -> Option<DeferredToolSources> {
        let plugins = crate::plugins::discover(
            scope.cwd,
            rho_other_agents::paths::home_dir().as_deref(),
            scope.environment.project_trust(),
        );
        crate::plugins::log(&plugins.report);
        let mut mcp = scope.config.mcp.clone();
        mcp.merge(plugins.mcp);
        let plan = ToolSourcePlan::new(scope, McpSessionPlan::Connect, mcp);
        let (pending, load) = if plan.is_empty() {
            (plan.connecting(), None)
        } else {
            let (pending, load) = plan.defer();
            (pending, Some(load))
        };
        self.attach_mcp(pending.mcp);
        load
    }

    /// Puts what `sources` loaded into the tool set, and logs what did not
    /// load. Call once [`DeferredToolSources::is_loaded`].
    pub async fn attach_tool_sources(&mut self, sources: DeferredToolSources) {
        match sources.outcome().await {
            Ok(outcome) => {
                self.attach_mcp(outcome.mcp);
                self.attach_openapi(outcome.openapi);
            }
            // Say so, or the inventory reads `connecting` until the session ends.
            Err(error) => {
                let mut report = self.mcp_report().clone();
                report.fail_connecting(&format!("MCP connect did not finish: {error}"));
                self.attach_mcp(McpConnectOutcome {
                    report,
                    bundle: None,
                    catalog: McpCatalog::default(),
                });
            }
        }
        self.openapi_report().log_problems();
    }
}
