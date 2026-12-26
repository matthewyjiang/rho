use std::path::{Path, PathBuf};

use rho_sdk::SystemPrompt;
use tracing::Instrument;

use {
    crate::agent::{PromptPolicy, ToolCapability},
    crate::config::Config,
    crate::diagnostics::RuntimeDiagnostics,
    crate::prompt::{self, model_prompts::ModelPromptProblem, HostPrompt},
    crate::tools::{
        advisor::AdvisorSessionStore,
        sdk_registry::{AppToolSet, DelegationConfig, ToolSetOptions},
    },
};

use super::{active_prompt::ActivePrompt, agent_binding::BoundAgent};

/// When the model a session opens on is the one it runs on, which decides
/// when a broken prompt file of that model's refuses the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModelSettles {
    /// As it opens: the file refuses the open.
    AtOpen,
    /// Its host may first switch it to another, as a reopen does to the
    /// model the session saved: the file is kept as the problem
    /// `SessionRuntime::check_model_prompt` then reports, unless the switch
    /// replaced the prompt. The host must check it before the first turn.
    AfterOpen,
}

pub(crate) struct ToolsAndPromptOptions<'a> {
    pub(crate) model_settles: ModelSettles,
    pub(crate) config: &'a Config,
    pub(crate) config_path: PathBuf,
    pub(crate) cwd: &'a Path,
    pub(crate) no_system_prompt: bool,
    pub(crate) no_tools: bool,
    pub(crate) no_subagents: bool,
    pub(crate) questionnaire_enabled: bool,
    /// The session's A2UI surfaces, when its host's clients draw them.
    pub(crate) surfaces: Option<crate::tools::ui::SurfaceHost>,
    /// The session's side of the daemon's pull request service.
    pub(crate) pull_requests: Option<crate::app::pull_requests::PullRequestInbox>,
    /// The session's side of the daemon's triggers.
    pub(crate) triggers: Option<crate::app::triggers::TriggerInbox>,
    /// The session's way to the daemon's browser.
    pub(crate) browser: Option<crate::browser::SessionBrowser>,
    /// Whether this run can put an MCP server's question in front of a person.
    /// Only a host that answers questionnaires may declare `elicitation`.
    pub(crate) mcp_elicitation: crate::tools::mcp::McpElicitationSupport,
    /// Whether this run's host asks a person for a secret for the session's
    /// commands, which gives the session `request_secret`.
    pub(crate) session_secret_asks: crate::tools::request_secret::SessionSecretAsks,
    /// Whether this run starts MCP servers from user config and Agent Plugins
    /// and loads OpenAPI sources.
    pub(crate) tool_source_attach: ToolSourceAttach,
    /// Whether a configured MCP server may start a browser login. The host
    /// decides: probing stdin here would race the ACP transport's read of it.
    pub(crate) mcp_authorization: crate::tools::mcp::McpAuthorizationMode,
    /// Startup system-prompt model labels should wait on a models.dev
    /// catalog hydrate. Interactive sessions stay cache-only on the first
    /// frame and rewrite once if the hydrate lands before the first request.
    /// Automation stays cache-only so cold/offline launches do not block.
    pub(crate) await_catalog_names: bool,
    /// Interactive sessions spawn MCP connect and OpenAPI loading and paint a
    /// pending inventory so a slow server cannot stall the first frame.
    /// Automation still awaits.
    pub(crate) defer_tool_sources: bool,
    pub(crate) diagnostics: &'a RuntimeDiagnostics,
    pub(crate) agent: &'a BoundAgent,
    /// Added workspace directories: their AGENTS.md files join instruction
    /// discovery, and delegated agents inherit them.
    pub(crate) added_dirs: &'a crate::added_dirs::AddedDirs,
    /// Whether `process start` advertises `keep_warm`. Only a host that runs
    /// the cache warmer that honors it offers it.
    pub(crate) process_keep_warm: crate::tools::process::KeepWarmOffer,
    /// The environment the session's children see.
    pub(crate) environment: crate::session_environment::SessionEnvironment,
    /// Where delegated agents take capacity, and who else hears of them.
    pub(crate) subagent_pool: crate::app::subagent_pool::SubagentPool,
    /// The instructions the session's host gives its model, if any.
    pub(crate) host_prompt: Option<&'a HostPrompt>,
    /// Host instructions retained across model-specific behavioral
    /// replacement, such as a child's contract with its parent; after the
    /// host prompt's override, before its appended section.
    pub(crate) system_prompt_suffix: Option<&'a str>,
}

/// Whether this session loads external tool sources: MCP servers from user
/// config and Agent Plugins, and OpenAPI sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolSourceAttach {
    /// Merge plugin MCP into config, connect enabled servers, and load
    /// OpenAPI sources.
    Connect,
    /// Ignore user and plugin MCP and every OpenAPI source. No transports start.
    None,
}

/// When a session that attaches tool sources loads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolSourceLoad {
    /// Before the session opens.
    Inline,
    /// After it opens, so a slow server cannot hold the opening up. The
    /// session's prompts wait for them (see [`DeferredToolSources`]).
    Deferred,
}

/// External tools loaded at session start, together so one deferred job
/// settles them and the prompt and tool list are rebuilt once.
pub(crate) struct ToolSourcesOutcome {
    pub(crate) mcp: crate::tools::mcp::McpConnectOutcome,
    pub(crate) openapi: crate::tools::openapi::bundle::OpenApiLoadOutcome,
}

impl ToolSourcesOutcome {
    /// Connect MCP servers and load OpenAPI sources concurrently.
    async fn load(
        mcp_plan: crate::tools::mcp::McpSessionPlan,
        mcp_config: &crate::tools::mcp::config::McpConfig,
        mcp_options: crate::tools::mcp::McpSessionOptions,
        openapi: crate::tools::openapi::config::SourcePlans,
        openapi_options: crate::tools::openapi::bundle::LoadOptions,
    ) -> Self {
        let (mcp, openapi) = tokio::join!(
            crate::tools::mcp::McpConnectOutcome::run(mcp_plan, mcp_config, mcp_options),
            crate::tools::openapi::bundle::load(openapi, openapi_options),
        );
        Self { mcp, openapi }
    }
}

/// Tool sources a session loads after it opens, as the daemon's sessions
/// do. [`Self::loaded`] says when they finished without a borrow of the
/// session, so its host can wait for them while a turn holds the session.
/// Dropping it stops the load.
pub(crate) struct DeferredToolSources {
    relay: tokio::task::JoinHandle<Result<ToolSourcesOutcome, tokio::task::JoinError>>,
    load: tokio::task::AbortHandle,
    loaded: tokio::sync::watch::Receiver<bool>,
}

impl DeferredToolSources {
    pub(crate) fn follow(load: tokio::task::JoinHandle<ToolSourcesOutcome>) -> Self {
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
    pub(crate) fn loaded(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let mut loaded = self.loaded.clone();
        async move {
            // An error means the relay is gone, so the load is over too.
            let _ = loaded.wait_for(|loaded| *loaded).await;
        }
    }

    pub(crate) fn is_loaded(&self) -> bool {
        *self.loaded.borrow()
    }

    /// Reads `true` once the load finished, without a borrow of the session.
    pub(crate) fn progress(&self) -> tokio::sync::watch::Receiver<bool> {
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

pub(crate) struct ToolsAndPrompt {
    pub(crate) tools: AppToolSet,
    /// Stable across tool-list changes, rebuilt when the conversation model changes.
    pub(super) prompt: super::active_prompt::ActivePrompt,
    pub(crate) prompt_template: Option<prompt::ModelPromptTemplate>,
    /// In-flight MCP connect and OpenAPI loading when the interactive host
    /// deferred them off the first frame. `None` when they were awaited or
    /// skipped.
    pub(crate) pending_tool_sources: Option<tokio::task::JoinHandle<ToolSourcesOutcome>>,
}

/// Capability resolution plus system prompt assembly for root interactive and
/// automation startup. Claude-cli agents bind no Rho host tools; root runs still
/// use the Rho loop and parent config, with Claude execution via AgentExecutor
/// for delegated runs.
pub(crate) async fn assemble_tools_and_prompt(
    options: ToolsAndPromptOptions<'_>,
) -> anyhow::Result<ToolsAndPrompt> {
    let native_runtime = options.agent.rho_capabilities().is_some();
    let mut capabilities = options
        .agent
        .rho_capabilities()
        .cloned()
        .unwrap_or_default();
    if options.no_subagents {
        capabilities.remove(&ToolCapability::Agent);
        capabilities.remove(&ToolCapability::Agents);
    }
    if !options.questionnaire_enabled {
        capabilities.remove(&ToolCapability::Questionnaire);
    }
    if options.surfaces.is_none() {
        capabilities.remove(&ToolCapability::Ui);
    }
    if options.pull_requests.is_none() {
        capabilities.remove(&ToolCapability::PullRequests);
    }
    if options.triggers.is_none() {
        capabilities.remove(&ToolCapability::Triggers);
    }
    if options.browser.is_none() {
        capabilities.remove(&ToolCapability::Browser);
    }
    // The capability says the run may offer the advisor; config says whether it
    // does right now. Advisor mode on with no advisor model configured is a real
    // state, and the TUI surfaces it.
    let advisor_capable = capabilities.contains(&ToolCapability::Advisor);
    let launch_delegation_enabled = capabilities.contains(&ToolCapability::Agent);
    let delegation_enabled =
        launch_delegation_enabled || capabilities.contains(&ToolCapability::Agents);
    // Agent Plugins contribute skills through ordinary skill discovery, MCP
    // servers through the generic native MCP configuration, and agents
    // through the agent catalog's own discovery.
    let project_trust = options.environment.project_trust();
    let plugin_discovery = crate::plugins::discover(
        options.cwd,
        crate::paths::home_dir().as_deref(),
        project_trust,
    );
    crate::plugins::log(&plugin_discovery.report);
    let crate::plugins::PluginDiscovery {
        skills: plugin_skills,
        mcp: plugin_mcp,
        agents: _,
        report: _,
    } = plugin_discovery;
    let mcp_config = mcp_config_for_attach(options.config, plugin_mcp, options.tool_source_attach);
    // One decision for every external tool source, so MCP and OpenAPI attach
    // together or not at all.
    let attach_tool_sources = native_runtime
        && !options.no_tools
        && options.tool_source_attach == ToolSourceAttach::Connect;
    let mcp_plan = if attach_tool_sources {
        crate::tools::mcp::McpSessionPlan::Connect
    } else if !native_runtime {
        crate::tools::mcp::McpSessionPlan::Inventory(
            crate::tools::mcp::McpLoadMode::UnsupportedAgent,
        )
    } else {
        crate::tools::mcp::McpSessionPlan::Inventory(crate::tools::mcp::McpLoadMode::ToolsDisabled)
    };
    // MCP servers and OpenAPI sources take the session's environment as it is
    // when they load (#1659); MCP tool calls send the caller context current
    // when they run (#1765).
    let ambient = options.environment.current();
    let mcp_options = crate::tools::mcp::McpSessionOptions::new(
        options.config.max_output_bytes,
        crate::tools::mcp::McpRoots::for_workspace(options.cwd),
        options.mcp_authorization,
        options.environment.clone(),
    )
    .with_elicitation(options.mcp_elicitation);
    // A session that connects servers can reconcile them again later.
    let reload_options = attach_tool_sources.then(|| mcp_options.clone());
    let openapi_plans = if attach_tool_sources {
        crate::tools::openapi::config::OpenApiSources::discover(
            &options.config.openapi,
            &options.config_path,
            options.cwd,
            project_trust.openapi,
        )
        .plan(&|name| ambient.read(name))
    } else {
        crate::tools::openapi::config::SourcePlans::default()
    };
    let openapi_options =
        crate::tools::openapi::bundle::LoadOptions::new(options.config.max_output_bytes);
    // A source that failed planning still defers, so its error reaches the
    // transcript through the same path as a failed download.
    let defer = options.defer_tool_sources
        && attach_tool_sources
        && (mcp_config.has_enabled_servers() || !openapi_plans.is_empty());
    let (sources, pending_tool_sources) = if defer {
        let pending_report =
            crate::tools::mcp::McpSessionReport::from_config_connecting(&mcp_config);
        let connect_config = mcp_config.clone();
        let connect_options = mcp_options.clone();
        let handle = tokio::spawn(
            async move {
                ToolSourcesOutcome::load(
                    crate::tools::mcp::McpSessionPlan::Connect,
                    &connect_config,
                    connect_options,
                    openapi_plans,
                    openapi_options,
                )
                .await
            }
            .instrument(tracing::info_span!("startup.tool_sources")),
        );
        let pending = ToolSourcesOutcome {
            mcp: crate::tools::mcp::McpConnectOutcome {
                report: pending_report,
                bundle: None,
                catalog: crate::tools::mcp::McpCatalog::default(),
            },
            openapi: crate::tools::openapi::bundle::OpenApiLoadOutcome::default(),
        };
        (pending, Some(handle))
    } else {
        let loaded = ToolSourcesOutcome::load(
            mcp_plan,
            &mcp_config,
            mcp_options,
            openapi_plans,
            openapi_options,
        )
        .await;
        // Hosts that load inline have no transcript yet, so problems go to
        // the log, as MCP connect failures do. Deferred loads show them.
        for problem in loaded
            .openapi
            .report
            .errors
            .iter()
            .chain(&loaded.openapi.report.warnings)
        {
            tracing::warn!("{problem}");
        }
        (loaded, None)
    };
    let ToolSourcesOutcome { mcp, openapi } = sources;
    let mut tools = if options.no_tools {
        AppToolSet::disabled_for(options.environment.credentials())
            .with_mcp(mcp)
            .with_person_browser(options.browser.clone())
    } else {
        let mut tool_options = ToolSetOptions::new(capabilities)
            .process_keep_warm(options.process_keep_warm)
            .environment(options.environment.clone())
            .surfaces(options.surfaces.clone())
            .pull_requests(options.pull_requests.clone())
            .triggers(options.triggers.clone())
            .browser(options.browser.clone());
        tool_options.session_secret_asks = options.session_secret_asks;
        let workflow_tracker = crate::tools::workflow_tracker::WorkflowRunTracker::new();
        tool_options = tool_options.workflow_tracker(workflow_tracker.clone());
        if advisor_capable {
            tool_options = tool_options.advisor(AdvisorSessionStore::new());
        }
        if delegation_enabled {
            tool_options = tool_options.delegation(DelegationConfig::new(
                options.cwd.to_path_buf(),
                options.config_path.clone(),
                /*catalog*/ None,
                options.subagent_pool.clone(),
            ));
        }
        if options
            .agent
            .rho_capabilities()
            .is_some_and(|capabilities| capabilities.contains(&ToolCapability::Workflow))
        {
            tool_options = tool_options.workflow(super::workflow_cli::workflow_tool_service(
                options.cwd.to_path_buf(),
                Some(options.config_path.clone()),
                workflow_tracker,
                options.subagent_pool.clone(),
                options.environment.clone(),
            ));
        }
        AppToolSet::new(options.config, options.diagnostics.clone(), tool_options).with_mcp(mcp)
    };
    tools.attach_openapi(openapi);
    if let Some(reload_options) = reload_options {
        tools.allow_mcp_reload(reload_options, options.session_secret_asks);
    }
    tools.allow_session_secrets(options.session_secret_asks);
    if let Some(manager) = tools.subagents() {
        manager.update_added_dirs(options.added_dirs.clone());
    }
    let mcp_report = tools.mcp_report().clone();
    let openapi_report = tools.openapi_report().clone();
    let specs = tools.specs();
    let suffix = options.system_prompt_suffix;
    let (prompt, prompt_template) = match prompt_base(options.agent, options.no_system_prompt) {
        PromptBase::Untemplated(replacing) => (
            untemplated_prompt(replacing, options.host_prompt, suffix),
            None,
        ),
        PromptBase::Template(extra) => {
            // The bound model, not the host one: a delegated agent that
            // pins its own model must be told the model it is running on.
            let running = options.agent.prompt_model()?;
            let advisor = advisor_capable
                .then(|| crate::tools::advisor::advisor_model(options.config))
                .flatten()
                .map(crate::model_identity::PromptModel::from_internal_agent);
            // Interactive sessions stay cache-only on the first frame. A
            // later one-shot rewrite can land display names if hydrate
            // finishes before the first request. Automation stays cache-only.
            if options.await_catalog_names {
                rho_providers::model::ensure_model_catalog_names().await;
            }
            let mut template = prompt::system_prompt_template_with_plugin_skills(
                &specs,
                options.cwd,
                advisor.as_ref(),
                plugin_skills,
            );
            template.replace_tool_sources(&mcp_report, &openapi_report, &tools.script_only_tools());
            template.set_added_dirs(options.added_dirs);
            let mut retained = String::new();
            if !launch_delegation_enabled {
                prompt::append_subagents_disabled_instruction(&mut retained);
            }
            template.append_retained(&retained);
            template.append_agent_instructions(extra);
            if let Some(suffix) = suffix {
                template.append_retained(&format!("\n\n{suffix}"));
            }
            template.set_host_prompt(options.host_prompt.cloned());
            let built = match (options.model_settles, template.build(&running)) {
                (_, Ok(built)) => Ok(ActivePrompt::from_prepared(built)),
                (ModelSettles::AtOpen, Err(error)) => Err(error),
                (ModelSettles::AfterOpen, Err(error)) => {
                    error.downcast::<ModelPromptProblem>().map(|problem| {
                        ActivePrompt::from_prepared(template.render(&running, /*selected*/ None))
                            .refusing(problem)
                    })
                }
            };
            let prompt = match built {
                Ok(prompt) => prompt,
                Err(error) => {
                    if let Some(pending) = pending_tool_sources {
                        pending.abort();
                    }
                    tools.shutdown().await;
                    return Err(error);
                }
            };
            // Advisor steering lives on the tool description / enable
            // notice, not here, so mid-session /advisor toggles never
            // require a prompt rewrite.
            (prompt, Some(template))
        }
    };
    prompt.install(options.diagnostics, tools.advisor());
    options.diagnostics.update_tools(&specs);
    Ok(ToolsAndPrompt {
        tools,
        prompt,
        prompt_template,
        pending_tool_sources,
    })
}

/// Where a session's system prompt starts from.
pub(crate) enum PromptBase<'a> {
    /// Rho's prompt template, with the instructions the agent adds.
    Template(&'a str),
    /// No template: the prompt of an agent whose own replaces Rho's, or
    /// none when the session leaves Rho's prompt out.
    Untemplated(Option<&'a str>),
}

/// Where the system prompt of a session running `agent` starts from, when
/// it leaves Rho's prompt out (`no_system_prompt`) or not.
pub(crate) fn prompt_base(agent: &BoundAgent, no_system_prompt: bool) -> PromptBase<'_> {
    match agent.prompt() {
        _ if no_system_prompt => PromptBase::Untemplated(None),
        PromptPolicy::Replace(text) => PromptBase::Untemplated(Some(text)),
        PromptPolicy::Extend(extra) => PromptBase::Template(extra),
    }
}

/// The prompt of a session without a template, laid out as a template's
/// is: the agent's `replacing` prompt ([`PromptBase::Untemplated`]), or the
/// host's override in its place; then `suffix`; then the host's appended
/// section. Without Rho's prompt or an agent's, or with an empty one, the
/// host's text stands alone.
pub(crate) fn untemplated_prompt(
    replacing: Option<&str>,
    host: Option<&HostPrompt>,
    suffix: Option<&str>,
) -> ActivePrompt {
    let replacing = match (replacing, host) {
        (Some(""), Some(_)) => None,
        (Some(""), None) => Some("You are a coding agent.".to_owned()),
        (text, _) => text.map(str::to_owned),
    };
    let (lead, section) = match host {
        None => (replacing, None),
        Some(host) => match (host.override_text(), replacing) {
            (Some(text), _) => (Some(text.to_owned()), None),
            (None, Some(replacing)) => (Some(replacing), host.appended_section()),
            (None, None) => (Some(host.text.clone()), None),
        },
    };
    let mut prompt = ActivePrompt::new(
        lead.map_or(SystemPrompt::None, SystemPrompt::Custom),
        /*loaded*/ None,
        Vec::new(),
    );
    if let Some(suffix) = suffix {
        prompt.append_retained(&format!("\n\n{suffix}"));
    }
    if let Some(section) = section {
        prompt.append_retained(&section);
    }
    prompt
}

pub(super) fn mcp_config_for_attach(
    config: &Config,
    plugin_mcp: crate::tools::mcp::config::McpConfig,
    attach: ToolSourceAttach,
) -> crate::tools::mcp::config::McpConfig {
    match attach {
        ToolSourceAttach::None => crate::tools::mcp::config::McpConfig::default(),
        ToolSourceAttach::Connect => {
            let mut mcp_config = config.mcp.clone();
            mcp_config.merge(plugin_mcp);
            mcp_config
        }
    }
}

#[cfg(test)]
#[path = "tools_prompt_tests.rs"]
mod tests;
