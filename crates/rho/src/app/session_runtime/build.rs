use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_sdk::{hooks::HookHostLabels, provider::ModelProvider, SessionOptions};

use super::{
    ensure_auto_classifier_model, ApprovalPolicy, LeftOut, SessionPermission, UnattendedApprovals,
};
use crate::{added_dirs::AddedDirs, app::agent_binding::BoundAgent, config::mcp::McpConfig};
use crate::{
    app::{
        session_assembly::{
            assemble_session, ApprovalInputs, BuiltSession, HookStart, ModelOwner, SessionAssembly,
            SessionAssemblyOptions, SignIn,
        },
        subagent_messaging::NoticePoster,
        subagent_pool::SubagentPool,
        tools_prompt::{ModelSettles, ToolSourceAttach, ToolSourceLoad},
    },
    config::Config,
    credential_store::AppCredentialStore,
    diagnostics::RuntimeDiagnostics,
    session::{SessionOrigin, SessionProvenance, SessionTarget},
    tools::{mcp::McpAuthorizationMode, sdk_registry::AppToolSet},
};
use rho_bot::{BotSession, ChannelSession};

/// What a host gives every session build of one session: how it was
/// launched, what the host does for the session, and how each run is
/// shaped. Kept by the runtime, so an agent rebind builds the same way.
#[derive(Clone)]
pub(crate) struct SessionBuild {
    pub(crate) launch: SessionLaunch,
    pub(crate) host: HostCapabilities,
    /// What the session is for and how each of its runs is shaped.
    pub(crate) run: RunShape,
}

/// How the session was launched: process flags and the agent it launched
/// as.
#[derive(Clone)]
pub(crate) struct SessionLaunch {
    pub(crate) config_path: PathBuf,
    /// The parts the session leaves out, which its saves record.
    pub(crate) left_out: LeftOut,
    pub(crate) diagnostics: RuntimeDiagnostics,
    /// The agent the host launched with. A delegated rebind stays within its
    /// tools.
    pub(crate) agent: BoundAgent,
    /// Instructions appended to the session's system prompt, kept when a
    /// model prompt replaces the rest, such as a child's contract with its
    /// parent. Not part of the [`RunShape`]: it lives in the built prompt,
    /// which a permission mode rebuild reuses.
    pub(crate) prompt_suffix: Option<&'static str>,
    /// The instructions the session's host gives its model, which its saves
    /// record (see `host_prompt.rs`). Unlike the rest of the launch, a host
    /// may replace them mid-session (`SessionRuntime::set_host_prompt`):
    /// kept here, so a rebuild of the session, such as an agent rebind,
    /// keeps the current ones.
    pub(crate) host_prompt: Option<crate::prompt::HostPrompt>,
}

/// What the session's host does for it: whether it asks a person, who runs
/// its children and where those in process take capacity, who answers its
/// approvals, and what it serves its tools.
#[derive(Clone)]
pub(crate) struct HostCapabilities {
    pub(crate) live_tools: crate::tools::sdk_registry::LiveTools,
    /// Whether the host can put questions to a person.
    pub(crate) questions: QuestionSupport,
    /// Whether the host can ask a person for a secret and give it to the
    /// session's commands.
    pub(crate) session_secret_asks: crate::tools::request_secret::SessionSecretAsks,
    /// The session's A2UI surfaces, for a host whose clients draw them;
    /// `None` leaves the session without the `ui` tool. One host serves
    /// every tool set the session builds.
    pub(crate) surfaces: Option<crate::tools::ui::SurfaceHost>,
    /// The session's side of the daemon's pull request service, for a
    /// daemon root session; `None` leaves the session without the pull
    /// request tools. One whose idle turns the daemon doesn't start can't
    /// watch.
    pub(crate) pull_requests: Option<rho_pull_requests::PullRequestInbox>,
    /// The session's side of the daemon's triggers, for a session whose
    /// idle turns the daemon starts; `None` leaves the session without the
    /// `trigger` tool, and no trigger runs in it.
    pub(crate) triggers: Option<crate::app::triggers::TriggerInbox>,
    /// The work an earlier daemon's end took from the session.
    pub(crate) lost_work: Option<crate::app::lost_work::LostInbox>,
    /// The session's way to the daemon's browser, for a session the daemon
    /// runs; `None` leaves the session without the browser tools.
    pub(crate) browser: Option<crate::browser::SessionBrowser>,
    /// Where notices of the sessions this one starts through session
    /// control arrive, for a daemon session whose host starts its turns;
    /// `None` for a session nothing would wake to deliver them.
    pub(crate) peer_sessions: Option<crate::app::peer_sessions::PeerInbox>,
    /// Where the session marks its reports to the session that started it,
    /// for one started as an agent that reports to its starter, which gives
    /// it the `report_to_starter` tool; `None` for any other.
    pub(crate) starter_report: Option<crate::app::starter_report::StarterReport>,
    /// Who runs the `agent` tool's children.
    pub(crate) children: ChildAgents,
    /// Whether the host starts a turn when background work finishes idle.
    pub(crate) idle_turns: IdleTurns,
    /// Where the session's in-process agent runs take capacity: its
    /// subagents, and its workflow runs' agent nodes, which run in process
    /// even when the host's threads run its subagents.
    pub(crate) subagent_pool: SubagentPool,
    /// The environment the session's children see, shared by every tool
    /// set the session builds.
    pub(crate) environment: crate::session_environment::SessionEnvironment,
    /// Whether an MCP server's browser login may wait for a person.
    pub(crate) mcp_authorization: McpAuthorizationMode,
    /// Who answers the session's approval requests.
    pub(crate) approvals: ApprovalPolicy,
    /// The parent a delegated child posts notices to, which gives the
    /// session the `message_parent` tools.
    pub(crate) parent_notices: Option<Arc<dyn NoticePoster>>,
    /// Whether the host runs the session or only reads what it saved.
    pub(crate) session_use: SessionUse,
    /// When a session the host runs loads its MCP servers and OpenAPI
    /// sources: deferred, its prompts wait for them. A rebind loads its
    /// own inline, since it runs within a prompt.
    pub(crate) tool_sources: ToolSourceLoad,
    /// Whether the host keeps the provider prompt cache warm.
    pub(crate) cache_warming: CacheWarming,
    /// What each of the session's model requests waits on before it is
    /// sent; `None` sends them at once. Every runtime the session builds
    /// keeps it.
    pub(crate) model_requests: Option<Arc<dyn rho_sdk::ModelRequestGate>>,
    /// The session as one of the machine's bot; `None` for any other.
    pub(crate) bot: Option<BotSession>,
}

/// Whether a host runs a session or only reads what it saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionUse {
    /// The host runs its turns: the session connects its MCP servers and
    /// OpenAPI sources and starts its workspace's hooks as it opens, and
    /// opens without a credential for its model only when the host signs in
    /// later.
    Run(SignIn),
    /// The host reads what the session saved, then shuts it down without a
    /// turn: nothing of the session starts, neither tool sources nor hooks,
    /// and opening it saves nothing to its file.
    Read,
}

impl HostCapabilities {
    /// What the session may do as one that answers in a channel of the
    /// machine's bot, if it is one.
    pub(super) fn channel(&self) -> Option<&ChannelSession> {
        self.bot.as_ref()?.channel()
    }

    /// A host nobody watches live (`rho run`, Rho subagents, workflow
    /// nodes): it asks nobody, the session decides its approvals with
    /// `approvals`, and its children run in this process on its own pool.
    pub(crate) fn unattended(
        live_tools: crate::tools::sdk_registry::LiveTools,
        approvals: UnattendedApprovals,
    ) -> Self {
        Self {
            live_tools,
            questions: QuestionSupport::Unavailable,
            session_secret_asks: crate::tools::request_secret::SessionSecretAsks::Unavailable,
            surfaces: None,
            pull_requests: None,
            triggers: None,
            lost_work: None,
            browser: None,
            peer_sessions: None,
            starter_report: None,
            children: ChildAgents::InProcess,
            idle_turns: IdleTurns::Never,
            subagent_pool: SubagentPool::Own,
            environment: Default::default(),
            mcp_authorization: McpAuthorizationMode::from_process(),
            approvals: ApprovalPolicy::Unattended(approvals),
            parent_notices: None,
            session_use: SessionUse::Run(SignIn::Required),
            tool_sources: ToolSourceLoad::Inline,
            cache_warming: CacheWarming::None,
            model_requests: None,
            bot: None,
        }
    }
}

/// Whether the session's host runs a cache warmer (see
/// [`crate::cache_warm`]), which decides whether `process start` offers
/// `keep_warm`. The host chooses as the session opens, so a rebuilt tool
/// set shares the first one's route, which hides the option while the
/// session's model cannot be pinged.
#[derive(Clone, Debug)]
pub(crate) enum CacheWarming {
    /// Nothing warms the cache, so `keep_warm` stays hidden.
    None,
    /// The host warms the cache while a `keep_warm` process holds it. The
    /// route says whether the session's current model can be pinged, which
    /// the session keeps up to date as its provider changes.
    // Only the daemon warms a session it runs.
    Host(crate::tools::process::CacheWarmRoute),
    /// The host never pings, so `keep_warm` stays hidden, but it follows
    /// what the cache holds, to compact a quiet session it marks for that.
    Followed(crate::tools::process::CacheWarmRoute),
}

impl CacheWarming {
    /// What `process start` offers under this host.
    pub(super) fn offer(&self) -> crate::tools::process::KeepWarmOffer {
        match self {
            Self::None | Self::Followed(_) => crate::tools::process::KeepWarmOffer::Hidden,
            Self::Host(route) => crate::tools::process::KeepWarmOffer::Offered(route.clone()),
        }
    }

    /// Records that `provider` is the session's model from now on: whether
    /// it can send a capped ping, and that its cache holds nothing of the
    /// session yet.
    pub(super) fn bind(&self, provider: &dyn rho_sdk::provider::ModelProvider) {
        match self {
            Self::None => {}
            Self::Host(route) | Self::Followed(route) => {
                route.set_supported(provider.honors_max_output_tokens());
                route.prefix_dropped();
            }
        }
    }

    /// Records a reasoning level change on `model`. Where effort is part of
    /// the cached prefix, the next request rewrites it, as after a model
    /// switch.
    pub(super) fn reasoning_changed(&self, model: &rho_sdk::model::ModelIdentity) {
        match self {
            Self::None => {}
            Self::Host(route) | Self::Followed(route) => {
                if !rho_providers::providers::openai::reasoning_change_preserves_prefix(model) {
                    route.prefix_dropped();
                }
            }
        }
    }

    /// The route the host reads what the cache holds from, when it follows
    /// it.
    pub(crate) fn route(&self) -> Option<&crate::tools::process::CacheWarmRoute> {
        match self {
            Self::None => None,
            Self::Host(route) | Self::Followed(route) => Some(route),
        }
    }
}

/// What a session is for and how each of its runs is shaped. Every SDK
/// runtime the session builds, when it opens and again for a permission
/// mode change, takes all of it: each build site destructures it whole, so
/// a new knob cannot reach one and miss the other.
#[derive(Clone)]
pub(crate) struct RunShape {
    /// What the session is for, which decides whose work its model usage
    /// is recorded as and the origin a new session's file records.
    pub(crate) role: SessionRole,
    /// The most model steps one run may take; `None` keeps the configured
    /// step limit. `rho run --max-steps` and an agent's step limit set it.
    pub(crate) max_steps: Option<NonZeroUsize>,
    /// Labels every hook envelope of the session carries, such as a
    /// workflow node's.
    pub(crate) hook_labels: HookHostLabels,
}

/// What a session is for. Its model usage is recorded as an agent's or a
/// subagent's from it, a delegated child's usage and hooks also naming the
/// session that started it, and a new session's file records its origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SessionRole {
    /// A person's session in the interactive TUI.
    #[expect(dead_code, reason = "the TUI builds on the runtime in a later PR")]
    Interactive,
    /// A session the rho daemon hosts, which its clients prompt.
    Daemon,
    /// `rho run`'s session.
    Run,
    /// A Rho subagent `parent` started through the `agent` tool. Every host
    /// binds its session as the subagent manager's parent before its first
    /// turn, so a subagent always has one; only workflow nodes run
    /// parentless.
    Subagent {
        parent: rho_sdk::SessionId,
        /// The workspace `parent` is saved in, `None` while it has no file.
        /// An id is unique only within a workspace, so the subagent's file
        /// records both to name its parent.
        parent_workspace: Option<PathBuf>,
    },
    /// An agent node of a workflow run, which no session started.
    WorkflowNode,
}

impl SessionRole {
    /// The usage purpose the session's requests are recorded under.
    pub(super) fn usage_purpose(&self) -> &'static str {
        match self {
            Self::Interactive | Self::Daemon | Self::Run => "agent",
            Self::Subagent { .. } | Self::WorkflowNode => "subagent",
        }
    }

    /// The session that delegated this one, which its usage and status
    /// name.
    pub(crate) fn parent(&self) -> Option<&rho_sdk::SessionId> {
        match self {
            Self::Subagent { parent, .. } => Some(parent),
            Self::Interactive | Self::Daemon | Self::Run | Self::WorkflowNode => None,
        }
    }

    /// Where a new session's file records it came from: the host that
    /// created it and, for a subagent of a saved session, that parent, so
    /// deleting the parent deletes it too. A workflow node records no
    /// parent: the workflow runtime does not know the session that started
    /// its run, if any. The session that started it through session
    /// control is not the role's to know: `SessionRuntime::open_new` takes
    /// it.
    pub(crate) fn provenance(&self) -> SessionProvenance {
        let (origin, parent) = match self {
            Self::Interactive => (SessionOrigin::Interactive, None),
            Self::Daemon => (SessionOrigin::Daemon, None),
            Self::Run => (SessionOrigin::Run, None),
            Self::Subagent {
                parent,
                parent_workspace,
            } => (
                SessionOrigin::Subagent,
                parent_workspace
                    .as_ref()
                    .map(|cwd| SessionTarget::new(parent.to_string(), cwd.clone())),
            ),
            Self::WorkflowNode => (SessionOrigin::WorkflowNode, None),
        };
        SessionProvenance {
            origin,
            parent,
            started_by: None,
        }
    }
}

/// Whether a host can put a question to a person, such as through an ACP
/// form elicitation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuestionSupport {
    Available,
    /// Sessions get neither the questionnaire tool nor the MCP elicitation
    /// capability, and a question that arrives anyway is declined.
    Unavailable,
}

/// Who runs the children the `agent` tool starts. Like its MCP servers,
/// the client that opens the session chooses it; nothing is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChildAgents {
    /// Subagents run in this process.
    InProcess,
    /// The host runs them as its own threads (T3 Code's, which `rho acp
    /// --t3code` asks for; see `tools::agent::install_host_delegation`), so
    /// its UI owns them. The agent nodes of the session's workflow runs
    /// still run in this process.
    // Only the daemon opens host-threads sessions.
    HostThreads,
}

/// Whether the host starts a turn of its own on the idle session when a
/// workflow run or background process of the session finishes. The client
/// that opens the session chooses it; nothing is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IdleTurns {
    /// A prompt waits for the work it started.
    Never,
    /// The host starts a turn that delivers the result, so no prompt waits.
    // Only the daemon starts turns of its own.
    Host,
}

/// Builds a session as `build` says, with the permission state of
/// `config`'s mode, for opening a session (see `open.rs`) or an agent rebind.
/// `config` is the session's config: the process config plus the host's MCP
/// servers. `added_dirs` is the session's set: launch `--add-dir` values,
/// plus the host's own roots.
pub(super) async fn build_session(
    build: &SessionBuild,
    agent: &BoundAgent,
    config: &Config,
    workspace: &Path,
    added_dirs: &AddedDirs,
    model_settles: ModelSettles,
    session_options: impl FnOnce(Arc<dyn ModelProvider>) -> anyhow::Result<SessionOptions>,
) -> anyhow::Result<(BuiltSession, SessionPermission)> {
    let credentials = build.host.environment.credentials();
    match build.run.role {
        // A daemon session opens in Auto without a classifier model: the
        // classifier denies every gated tool until a client picks a model and
        // sets Auto again.
        SessionRole::Daemon => {
            if config.permission_mode == rho_other_agents::permission::PermissionMode::Auto {
                crate::permission_classifier::check_screen_config(config, credentials.as_ref())?;
            }
        }
        SessionRole::Interactive
        | SessionRole::Run
        | SessionRole::Subagent { .. }
        | SessionRole::WorkflowNode => {
            ensure_auto_classifier_model(config, credentials.as_ref())?;
        }
    }
    // A session request can follow a terminal login another process saved,
    // even when startup itself succeeded without credentials.
    AppCredentialStore::reread_external_logins();
    // A host that cannot ask a person gets neither the questionnaire tool nor
    // the MCP capability, which Rho would then have to decline every time.
    let questions = match build.host.questions {
        QuestionSupport::Available => true,
        QuestionSupport::Unavailable => false,
    };
    let RunShape {
        role,
        max_steps,
        hook_labels,
    } = &build.run;
    // A session opened only to be read sends no model a prompt, so it keeps
    // the one it was saved with, and no broken prompt file stops the read.
    let (no_system_prompt, host_prompt) = match build.host.session_use {
        SessionUse::Run(_) => (
            build.launch.left_out.system_prompt,
            build.launch.host_prompt.as_ref(),
        ),
        SessionUse::Read => (true, None),
    };
    let SessionAssembly {
        built,
        workspace_root,
        session_writes,
    } = assemble_session(SessionAssemblyOptions {
        live_tools: build.host.live_tools,
        model_settles,
        config,
        config_path: build.launch.config_path.clone(),
        cwd: workspace,
        no_system_prompt,
        no_tools: build.launch.left_out.tools,
        questionnaire_enabled: questions,
        surfaces: build.host.surfaces.clone(),
        pull_requests: build.host.pull_requests.clone(),
        triggers: build.host.triggers.clone(),
        browser: build.host.browser.clone(),
        mcp_elicitation: if questions {
            crate::tools::mcp::McpElicitationSupport::Available
        } else {
            crate::tools::mcp::McpElicitationSupport::Unavailable
        },
        session_secret_asks: build.host.session_secret_asks,
        tool_source_attach: match build.host.session_use {
            SessionUse::Run(_) => ToolSourceAttach::Connect,
            SessionUse::Read => ToolSourceAttach::None,
        },
        tool_source_load: build.host.tool_sources,
        hook_start: match (build.host.session_use, build.host.channel()) {
            (SessionUse::Run(_), None) => HookStart::Start,
            // Other people's text starts no command of the user's, but what
            // his hooks forbid stays forbidden.
            (SessionUse::Run(_), Some(_)) => HookStart::Gate,
            (SessionUse::Read, _) => HookStart::Skip,
        },
        sign_in: match build.host.session_use {
            SessionUse::Run(sign_in) => sign_in,
            SessionUse::Read => SignIn::Optional,
        },
        model_owner: ModelOwner::Host,
        mcp_authorization: build.host.mcp_authorization,
        diagnostics: &build.launch.diagnostics,
        agent,
        max_steps: *max_steps,
        usage_purpose: role.usage_purpose(),
        usage_parent_session_id: role.parent().cloned(),
        hook_host_labels: hook_labels.clone(),
        added_dirs,
        environment: build.host.environment.clone(),
        subagent_pool: build.host.subagent_pool.clone(),
        process_keep_warm: build.host.cache_warming.offer(),
        model_requests: build.host.model_requests.clone(),
        channel: build.host.channel().cloned(),
        extend_tools: |mut tools: AppToolSet| {
            match &build.host.bot {
                Some(BotSession::Channel(channel)) => {
                    tools.add_channel_tools(
                        build.host.live_tools,
                        channel,
                        build.host.pull_requests.as_ref(),
                        config,
                    );
                    return tools;
                }
                Some(BotSession::Chat(chat)) => {
                    tools.add_bundle(crate::tools::message_channel::chat_bundle(chat.clone()));
                    if let Some(surfaces) = tools.surfaces() {
                        let chat = chat.clone();
                        surfaces.never_wait(move || chat.showed_surface());
                    }
                }
                None => {}
            }
            if let Some(inbox) = &build.host.peer_sessions {
                tools.bind_peer_sessions(inbox.for_agent(agent));
            }
            if let Some(report) = &build.host.starter_report {
                tools.add_bundle(crate::tools::report_to_starter::report_to_starter_bundle(
                    report.clone(),
                ));
                // It asks without waiting: nothing below the top of a tree
                // holds a turn open on a person.
                tools.bind_self_questions(report.questions().clone());
            }
            if let Some(poster) = &build.host.parent_notices {
                tools.add_bundle(crate::tools::message_parent_bundle(Arc::clone(poster)));
            }
            // After MCP attach, so the host's task tools are bound.
            match build.host.children {
                ChildAgents::InProcess => {}
                ChildAgents::HostThreads => crate::tools::agent::install_host_delegation(
                    &mut tools,
                    workspace,
                    config.max_output_bytes,
                    build.host.environment.project_trust(),
                ),
            }
            with_plan_exit(tools, build, agent, config)
        },
        system_prompt_suffix: build.launch.prompt_suffix,
        host_prompt,
        approval: |inputs: ApprovalInputs| Ok(build.host.approvals.wire(inputs)),
        session_options,
    })
    .await?;
    let permission = SessionPermission {
        mode: config.permission_mode,
        writes: session_writes,
        workspace_root,
    };
    Ok((built, permission))
}

/// `tools` with `exit_plan_mode` when `build` offers it to `agent`. Plan
/// approval goes through a permission prompt, which every host that answers
/// approvals answers, so leaving plan mode never depends on asking
/// questions. Like the TUI, only Rho-runtime agents get it; like `rho run`,
/// an unattended session does not.
pub(super) fn with_plan_exit(
    tools: AppToolSet,
    build: &SessionBuild,
    agent: &BoundAgent,
    config: &Config,
) -> AppToolSet {
    if !build.launch.left_out.tools
        && agent.rho_capabilities().is_some()
        && build.host.approvals.offers_plan_exit()
    {
        tools.with_plan_exit_host(config)
    } else {
        tools
    }
}

/// How a session built from `build` in `workspace`, with `host_mcp` from
/// its host, finds its MCP servers when they reload: as opening it did, the
/// host's on top of config's, and the plugins its project trust loads.
fn mcp_discovery(
    build: &SessionBuild,
    host_mcp: &McpConfig,
    workspace: &Path,
) -> crate::tools::mcp::McpDiscovery {
    let host_mcp = host_mcp.clone();
    let cwd = workspace.to_path_buf();
    let trust = build.host.environment.project_trust();
    crate::tools::mcp::McpDiscovery::new(build.launch.config_path.clone(), move |servers| {
        crate::app::configured_mcp::ConfiguredMcp::discover(
            &session_mcp(servers, &host_mcp),
            Some(&cwd),
            trust,
        )
        .merged()
    })
}

/// Tells the tools of `built`, built from `build` in `workspace`, where the
/// session's MCP servers come from: a reload finds them as opening did, and
/// the subagents it starts get `host_mcp`, its host's, as it does.
pub(super) fn bind_mcp_sources(
    built: &BuiltSession,
    build: &SessionBuild,
    host_mcp: &McpConfig,
    workspace: &Path,
) {
    built
        .tools
        .mcp_host()
        .set_discovery(mcp_discovery(build, host_mcp, workspace));
    if let Some(subagents) = built.tools.subagents() {
        subagents.update_host_mcp(host_mcp.clone());
    }
}

/// The process config with the host's MCP servers merged in.
pub(crate) fn session_config(process: &Config, host_mcp: &McpConfig) -> Config {
    Config {
        mcp: session_mcp(&process.mcp, host_mcp),
        ..process.clone()
    }
}

/// The process's MCP servers with the host's merged in.
pub(super) fn session_mcp(process: &McpConfig, host_mcp: &McpConfig) -> McpConfig {
    let mut mcp = process.clone();
    overlay_host_mcp(&mut mcp, host_mcp.clone());
    mcp
}

/// Overlays a host's MCP servers onto the process MCP config for one
/// session. A host entry replaces a config server of the same name for this
/// session only, because the host's entry carries session-specific
/// credentials; an invalid host entry suppresses it rather than connect it
/// under an identity the host meant to replace.
fn overlay_host_mcp(process: &mut McpConfig, host: McpConfig) {
    for invalid in &host.invalid_servers {
        if process.servers.remove(&invalid.identity).is_some() {
            tracing::warn!(server = %invalid.identity, "host MCP entry is invalid; not connecting the configured server it replaces");
        }
    }
    process.merge(host);
}
