use std::sync::Arc;

use rho_providers::credentials::CredentialStore;

use crate::{
    agent::{
        AgentCapabilities, AgentDefinition, AgentFingerprint, AgentId, AgentRuntimeSpec,
        AntigravityTool, ModelPolicy, PromptPolicy, ReasoningLevel, SessionModel, StarterHears,
        ToolCapability, ToolPolicy,
    },
    config::{AuthOrigin, Config, ConversationModel},
    runtime_options::RuntimeOptions,
};

#[path = "agent_binding_acp.rs"]
mod acp;
use acp::{
    bind_antigravity_runtime, bind_devin_runtime, frozen_antigravity_runtime, frozen_devin_runtime,
};
#[path = "agent_binding_claude.rs"]
mod claude;
use claude::bind_claude_runtime;
#[path = "agent_binding_model_override.rs"]
mod model_override;
pub(crate) use model_override::ModelOverride;
#[path = "agent_binding_cli_sessions.rs"]
mod cli_sessions;
pub(in crate::app) use cli_sessions::Launch;
pub(crate) use cli_sessions::{CliRunInputs, ExternalAgent};
pub(in crate::app) use cli_sessions::{ExternalLaunch, ResumedInstructions, SessionInstructions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentRole {
    InteractiveRoot,
    /// The root of a daemon session: an interactive root that an agent on
    /// an external runtime (Claude Code, Antigravity, Devin) may run too, since
    /// the daemon runs its turns one ACP process each.
    DaemonRoot,
    AutomationRoot,
    Delegated,
    Workflow,
}

#[derive(Clone, Debug)]
pub(crate) struct AgentInvocation {
    pub(crate) role: AgentRole,
    pub(crate) available_tools: AgentCapabilities,
}

/// Which of a root session's built-in tools its launch keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchTools {
    /// Every tool, the subagent tools when the config enables them.
    All,
    /// Every tool but the subagent tools: `--no-subagents`.
    NoSubagents,
    /// None: `--no-tools`.
    None,
}

impl LaunchTools {
    /// What a launch keeps when it leaves out every tool (`no_tools`) or
    /// the subagent tools (`no_subagents`); leaving out every tool wins.
    pub(crate) fn from_flags(no_tools: bool, no_subagents: bool) -> Self {
        match (no_tools, no_subagents) {
            (true, _) => Self::None,
            (false, true) => Self::NoSubagents,
            (false, false) => Self::All,
        }
    }
}

/// The built-in tools a root session on this platform starts from, before
/// its host's own policy: those its launch keeps, but the other platform's
/// shell, and no subagent tools when `config` disables them.
pub(crate) fn root_host_tools(config: &Config, launch: LaunchTools) -> AgentCapabilities {
    let subagents = match launch {
        LaunchTools::None => return AgentCapabilities::default(),
        LaunchTools::All => config.enable_subagents,
        LaunchTools::NoSubagents => false,
    };
    let mut tools = AgentCapabilities::all_host_tools();
    // web_search is gated after bind against the resolved provider/model.
    #[cfg(windows)]
    tools.remove(&ToolCapability::Bash);
    #[cfg(not(windows))]
    tools.remove(&ToolCapability::Powershell);
    if !subagents {
        tools.remove(&ToolCapability::Agent);
        tools.remove(&ToolCapability::Agents);
    }
    // The fixture matrix's progress tool, for every host that runs a root
    // session: in process and in the daemon alike.
    #[cfg(debug_assertions)]
    if std::env::var_os("RHO_TUI_TEST_MODE").as_deref() == Some(std::ffi::OsStr::new("matrix")) {
        tools.insert(ToolCapability::Extension(
            crate::tools::tui_fixture::NAME.into(),
        ));
    }
    tools
}

/// Capacity class for nested concurrency pools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CapacityClass {
    Rho,
    Claude,
    Antigravity,
    Devin,
}

/// Runtime-specific values produced by binding.
///
/// Callers must match exhaustively so Rho-shaped config and Claude spawn data
/// stay separate after bind.
#[derive(Clone, Debug)]
pub(crate) enum BoundRuntime {
    Rho {
        config: Box<Config>,
        capabilities: AgentCapabilities,
    },
    ClaudeCli {
        /// Claude model, byte-for-byte from the definition when set. `None`
        /// means inherit Claude's own default.
        model: Option<String>,
        tools: Vec<String>,
        inherit_claude_config: bool,
        /// Snapshot of the parent permission mode at bind time. Claude spawn
        /// maps this; it is not a Rho model/provider config.
        permission_mode: crate::permission::PermissionMode,
        /// Exact Claude `maxTurns` value from the configured step budget.
        max_turns: u64,
        /// Definition `reasoning:`. `None` inherits Claude's default effort.
        reasoning: Option<crate::agent::ReasoningLevel>,
        /// Select config options the agent opens its sessions with
        /// ([`crate::runtime_options`]).
        options: RuntimeOptions,
    },
    Antigravity {
        /// Session `model` config option. `None` keeps the server default.
        model: Option<String>,
        tools: Vec<AntigravityTool>,
        /// Snapshot of the parent permission mode at bind time; Auto / Allow
        /// edits / Supervised already failed at bind.
        permission_mode: crate::permission::PermissionMode,
        /// Select config options the agent opens its sessions with.
        options: RuntimeOptions,
    },
    Devin {
        /// Session `devin_version` config option. `None` keeps Devin's
        /// default.
        model: Option<String>,
        /// Snapshot of the parent permission mode at bind time; every mode
        /// but Bypass already failed at bind.
        permission_mode: crate::permission::PermissionMode,
        /// Select config options the agent opens its sessions with.
        options: RuntimeOptions,
    },
}

impl BoundRuntime {
    pub(crate) fn capacity_class(&self) -> CapacityClass {
        match self {
            Self::Rho { .. } => CapacityClass::Rho,
            Self::ClaudeCli { .. } => CapacityClass::Claude,
            Self::Antigravity { .. } => CapacityClass::Antigravity,
            Self::Devin { .. } => CapacityClass::Devin,
        }
    }

    /// The runtime this was bound for.
    fn runtime(&self) -> crate::agent::AgentRuntime {
        match self {
            Self::Rho { .. } => crate::agent::AgentRuntime::Rho,
            Self::ClaudeCli { .. } => crate::agent::AgentRuntime::ClaudeCli,
            Self::Antigravity { .. } => crate::agent::AgentRuntime::Antigravity,
            Self::Devin { .. } => crate::agent::AgentRuntime::Devin,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct BoundAgent {
    pub(super) origin: Option<crate::agent::AgentOrigin>,
    definition: Arc<AgentDefinition>,
    fingerprint: AgentFingerprint,
    runtime: BoundRuntime,
    step_limit: u64,
}

impl BoundAgent {
    pub(super) fn builtin_lead(&self) -> bool {
        self.id().as_str() == crate::agent::LEAD_AGENT_ID
            && self.origin == Some(crate::agent::AgentOrigin::BuiltIn)
    }

    pub(crate) fn id(&self) -> &AgentId {
        &self.definition.id
    }

    pub(crate) fn fingerprint(&self) -> AgentFingerprint {
        self.fingerprint
    }

    pub(crate) fn definition(&self) -> &AgentDefinition {
        &self.definition
    }

    /// What a session bound as this agent saves of it: its id, its bound
    /// fingerprint, which a frozen binding takes from the plan rather than
    /// its stand-in definition (see `NodeSession::find`), and the
    /// instructions it runs with.
    pub(crate) fn saved(&self) -> crate::session::SavedAgent {
        crate::session::SavedAgent {
            id: self.id().as_str().to_owned(),
            fingerprint: self.fingerprint.to_string(),
            prompt: Some(self.definition.prompt.clone()),
        }
    }

    pub(crate) fn runtime(&self) -> &BoundRuntime {
        &self.runtime
    }

    /// The options its runtime's agent opens its sessions with: the
    /// definition's, or a frozen plan's, until a daemon session sets its
    /// own. `None` on rho's loop, which takes none.
    pub(crate) fn runtime_options(&self) -> Option<&RuntimeOptions> {
        match &self.runtime {
            BoundRuntime::Rho { .. } => None,
            BoundRuntime::ClaudeCli { options, .. }
            | BoundRuntime::Antigravity { options, .. }
            | BoundRuntime::Devin { options, .. } => Some(options),
        }
    }

    /// Rho-bound config. Claude-cli agents have no Rho provider/model config.
    pub(crate) fn rho_config(&self) -> Option<&Config> {
        match &self.runtime {
            BoundRuntime::Rho { config, .. } => Some(config.as_ref()),
            BoundRuntime::ClaudeCli { .. }
            | BoundRuntime::Antigravity { .. }
            | BoundRuntime::Devin { .. } => None,
        }
    }

    /// The model this launch will actually run on.
    ///
    /// Taken from the bound runtime rather than the definition, so a pinned
    /// model, an inherited one, and a Claude pass-through all report what this
    /// launch settled on.
    pub(crate) fn prompt_model(
        &self,
    ) -> Result<crate::model_identity::PromptModel, crate::config::ModelRequired> {
        use crate::model_identity::PromptModel;
        Ok(match &self.runtime {
            BoundRuntime::Rho { config, .. } => {
                PromptModel::from_conversation(config.require_conversation_model()?)
            }
            BoundRuntime::ClaudeCli { model, .. }
            | BoundRuntime::Antigravity { model, .. }
            | BoundRuntime::Devin { model, .. } => PromptModel::ExternalCli {
                runtime: self.runtime.runtime(),
                requested: model.clone(),
                resolved: None,
            },
        })
    }

    /// Rho-bound capabilities. Claude-cli agents do not bind host tools.
    pub(crate) fn rho_capabilities(&self) -> Option<&AgentCapabilities> {
        match &self.runtime {
            BoundRuntime::Rho { capabilities, .. } => Some(capabilities),
            BoundRuntime::ClaudeCli { .. }
            | BoundRuntime::Antigravity { .. }
            | BoundRuntime::Devin { .. } => None,
        }
    }

    pub(crate) fn step_limit(&self) -> u64 {
        self.step_limit
    }

    pub(crate) fn prompt(&self) -> &PromptPolicy {
        &self.definition.prompt
    }

    /// Identity stamped onto `result.json` at the Starting boundary.
    ///
    /// Reasoning is what bind settled on. Claude inherit is `None`.
    pub(crate) fn artifact_identity(&self) -> crate::run_artifacts::RunArtifactIdentity {
        match self.runtime() {
            BoundRuntime::ClaudeCli {
                model, reasoning, ..
            } => crate::run_artifacts::RunArtifactIdentity {
                agent_id: self.id().to_string(),
                agent_fingerprint: self.fingerprint().to_string(),
                provider: crate::agent::AgentRuntime::ClaudeCli
                    .model_provider()
                    .expect("an agent's runtime names its models")
                    .into(),
                // `None` means no model pin; Claude Code chooses.
                model: model.clone(),
                runtime: crate::agent::AgentRuntime::ClaudeCli,
                reasoning: *reasoning,
            },
            BoundRuntime::Rho { config, .. } => crate::run_artifacts::RunArtifactIdentity {
                agent_id: self.id().to_string(),
                agent_fingerprint: self.fingerprint().to_string(),
                // Only the TUI's root binds with no model, and it records
                // no run.
                provider: config
                    .conversation_model
                    .as_ref()
                    .map(|chosen| chosen.provider.clone())
                    .unwrap_or_default(),
                model: config
                    .conversation_model
                    .as_ref()
                    .map(|chosen| chosen.model.clone()),
                runtime: crate::agent::AgentRuntime::Rho,
                reasoning: Some(config.reasoning),
            },
            BoundRuntime::Antigravity { model, .. } | BoundRuntime::Devin { model, .. } => {
                let runtime = self.runtime.runtime();
                crate::run_artifacts::RunArtifactIdentity {
                    agent_id: self.id().to_string(),
                    agent_fingerprint: self.fingerprint().to_string(),
                    provider: runtime
                        .model_provider()
                        .expect("an agent's runtime names its models")
                        .into(),
                    // `None` means no model pin; the agent chooses.
                    model: model.clone(),
                    runtime,
                    reasoning: None,
                }
            }
        }
    }
}

pub(crate) struct AgentBinder;

impl AgentBinder {
    pub(crate) fn bind(
        definition: Arc<AgentDefinition>,
        invocation: AgentInvocation,
        host_config: &Config,
    ) -> anyhow::Result<BoundAgent> {
        Self::bind_with_model_override(
            definition,
            invocation,
            host_config,
            /*model_override*/ None,
        )
    }

    /// Per-call selection changes only the launch model, never the definition
    /// identity, prompt, capabilities, or host permission ceiling. The model
    /// is chosen among those this process's own credentials can use: right
    /// for a command that acts for its terminal, never for a session, which
    /// binds with [`Self::bind_with_credentials`].
    pub(crate) fn bind_with_model_override(
        definition: Arc<AgentDefinition>,
        invocation: AgentInvocation,
        host_config: &Config,
        model_override: Option<ModelOverride<'_>>,
    ) -> anyhow::Result<BoundAgent> {
        Self::bind_with_credentials(
            definition,
            invocation,
            host_config,
            model_override,
            &crate::credential_store::AppCredentialStore,
        )
    }

    /// [`Self::bind_with_model_override`] choosing the model among those
    /// `store` can use: the credentials of the session the agent runs in
    /// (see [`crate::session_environment::SessionEnvironment::credentials`]).
    pub(crate) fn bind_with_credentials(
        definition: Arc<AgentDefinition>,
        invocation: AgentInvocation,
        host_config: &Config,
        model_override: Option<ModelOverride<'_>>,
        store: &dyn CredentialStore,
    ) -> anyhow::Result<BoundAgent> {
        if model_override.is_some()
            && definition.runtime.runtime() != crate::agent::AgentRuntime::Rho
        {
            anyhow::bail!(
                "agent '{}': per-call model overrides require runtime rho, not {}",
                definition.id,
                definition.runtime.runtime()
            );
        }
        // A runtime's session agent runs daemon sessions alone, so a caller
        // that named a user's agent of that id before rho reserved it fails
        // here rather than run the built-in one.
        if let Some(runtime) = crate::agent::session_agent_runtime(definition.id.as_str()) {
            if invocation.role != AgentRole::DaemonRoot {
                anyhow::bail!(
                    "agent '{}' runs only daemon sessions on {runtime}; give an agent of yours another id",
                    definition.id
                );
            }
        }
        // An agent that reports to the session that starts it needs turns
        // of its own to be woken for, which no delegated run or workflow
        // node has; one the `agent` tool names though it was never offered
        // fails here rather than run without them.
        match (definition.starter_hears, invocation.role) {
            (StarterHears::Reports, AgentRole::Delegated | AgentRole::Workflow) => anyhow::bail!(
                "agent '{}' reports to the session that starts it, so it runs only as a session; start it with the sessions tool",
                definition.id
            ),
            (StarterHears::Reports, AgentRole::InteractiveRoot | AgentRole::DaemonRoot | AgentRole::AutomationRoot)
            | (StarterHears::TurnEnds, _) => {}
        }
        let fingerprint = definition.fingerprint();
        // Only Rho agents take a configured `[internal_agents.<id>]` entry; an
        // entry for any other runtime fails here instead of being ignored.
        let configured = crate::agent::configured_model(&definition, &host_config.internal_agents)?;
        let runtime = match &definition.runtime {
            AgentRuntimeSpec::Rho {
                tools,
                model,
                reasoning,
            } => {
                // The configured entry replaces the definition's model; an
                // explicit per-call selection still wins over both.
                let (model, reasoning) =
                    crate::agent::effective_rho_model(model, *reasoning, configured.as_ref());
                let mut config = bind_rho_config(
                    definition.id.as_str(),
                    model,
                    reasoning,
                    host_config,
                    model_override,
                    store,
                )?;
                // Every Rho session, root or child, binds here, so none
                // starts without a model: an agent or request that names a
                // whole model has one, and the rest run on the conversation
                // model, unset until someone chooses. The interactive TUI
                // binds before its setup can choose one; each session it
                // runs binds again in the daemon.
                if invocation.role != AgentRole::InteractiveRoot {
                    config.require_conversation_model()?;
                }
                apply_fast_mode(&definition.id, model, invocation.role, &mut config)?;
                BoundRuntime::Rho {
                    capabilities: bind_rho_capabilities(&definition, tools, &invocation)?,
                    config: Box::new(config),
                }
            }
            AgentRuntimeSpec::ClaudeCli(config) => {
                bind_claude_runtime(&definition, config, &invocation, host_config)?
            }
            AgentRuntimeSpec::Antigravity(config) => {
                bind_antigravity_runtime(&definition, config, &invocation, host_config)?
            }
            AgentRuntimeSpec::Devin(config) => {
                bind_devin_runtime(&definition, config, &invocation, host_config)?
            }
        };
        Ok(BoundAgent {
            origin: None,
            definition,
            fingerprint,
            runtime,
            step_limit: super::sdk_config::run_step_limit().get() as u64,
        })
    }

    /// Rebuilds a launch object only from metadata stored in a frozen graph.
    ///
    /// This path does not discover, open, or bind an agent definition. Current
    /// config supplies credentials and can narrow permission mode, but every
    /// provider, model, prompt, capability, and step choice comes from `frozen`.
    pub(crate) fn bind_frozen(
        frozen: &crate::workflow::ResolvedAgent,
        current_config: &Config,
        current_tools: &AgentCapabilities,
    ) -> anyhow::Result<BoundAgent> {
        let id = AgentId::new(frozen.agent_id.clone())?;
        let fingerprint = frozen.fingerprint.parse::<AgentFingerprint>()?;
        let prompt = decode_frozen_prompt_policy(&frozen.prompt_policy)?;
        let permission_mode = narrower_permission_mode(
            parse_permission_mode(&frozen.permission_ceiling)?,
            current_config.permission_mode,
        );
        let definition = Arc::new(AgentDefinition {
            id,
            description: "frozen workflow agent".into(),
            prompt,
            runtime: AgentRuntimeSpec::default(),
            // A workflow node is no session's started session.
            starter_hears: StarterHears::TurnEnds,
            session_model: SessionModel::StartedSessions,
        });
        let runtime = match frozen.runtime {
            crate::workflow::AgentRuntime::Rho => {
                let mut config = current_config.clone();
                run_frozen_model(frozen, &mut config);
                if let Some(reasoning) = &frozen.reasoning {
                    config.reasoning = reasoning.parse().map_err(|_| {
                        anyhow::anyhow!("frozen agent reasoning is invalid: '{reasoning}'")
                    })?;
                }
                // Plan time already validated support; never inherit the
                // current session's /fast.
                config.fast_mode = frozen.fast;
                config.permission_mode = permission_mode;
                let capabilities = frozen_capabilities(frozen, current_tools);
                BoundRuntime::Rho {
                    config: Box::new(config),
                    capabilities,
                }
            }
            crate::workflow::AgentRuntime::Antigravity => {
                frozen_antigravity_runtime(frozen, permission_mode)?
            }
            crate::workflow::AgentRuntime::Devin => frozen_devin_runtime(frozen, permission_mode)?,
            crate::workflow::AgentRuntime::RetiredCursor => {
                return Err(retired_runtime_refusal(frozen))
            }
            crate::workflow::AgentRuntime::ClaudeCli => {
                // Plans frozen for the retired `claude -p` runtime recorded its
                // argv and froze the `claude` binary, which cannot speak ACP.
                if !frozen.arguments.is_empty() {
                    anyhow::bail!(
                        "frozen agent '{}' was planned for the retired `claude -p` runtime; plan the workflow again",
                        frozen.agent_id
                    );
                }
                let reasoning = frozen
                    .reasoning
                    .as_deref()
                    .map(|reasoning| reasoning.parse())
                    .transpose()
                    .map_err(|_| anyhow::anyhow!("frozen Claude reasoning is invalid"))?;
                BoundRuntime::ClaudeCli {
                    model: frozen.model.clone(),
                    tools: frozen.capabilities.iter().cloned().collect(),
                    inherit_claude_config: false,
                    permission_mode,
                    max_turns: frozen.step_limit,
                    reasoning: crate::claude_runtime::fence::require_claude_reasoning(reasoning)
                        .map_err(|error| anyhow::anyhow!("agent '{}': {error}", frozen.agent_id))?,
                    options: frozen.options.clone(),
                }
            }
        };
        Ok(BoundAgent {
            origin: None,
            definition,
            fingerprint,
            runtime,
            step_limit: frozen.step_limit,
        })
    }
}

fn decode_frozen_prompt_policy(encoded: &str) -> anyhow::Result<PromptPolicy> {
    if let Some(text) = encoded.strip_prefix("extend:") {
        Ok(PromptPolicy::Extend(text.to_owned()))
    } else if let Some(text) = encoded.strip_prefix("replace:") {
        Ok(PromptPolicy::Replace(text.to_owned()))
    } else {
        anyhow::bail!("frozen prompt policy is invalid")
    }
}

fn frozen_capabilities(
    frozen: &crate::workflow::ResolvedAgent,
    current_tools: &AgentCapabilities,
) -> AgentCapabilities {
    let mut tools = crate::agent::ToolCapabilitySet::new();
    for name in &frozen.capabilities {
        let capability = ToolCapability::parse(name.clone());
        if current_tools.contains(&capability) {
            tools.insert(capability);
        }
    }
    let mut capabilities = AgentCapabilities::new(tools);
    for forbidden in [
        ToolCapability::Advisor,
        ToolCapability::Agent,
        ToolCapability::Agents,
        ToolCapability::Questionnaire,
        ToolCapability::Rho,
        ToolCapability::Workflow,
    ] {
        capabilities.remove(&forbidden);
    }
    capabilities
}

fn parse_permission_mode(value: &str) -> anyhow::Result<crate::permission::PermissionMode> {
    value
        .parse()
        .map_err(|error| anyhow::anyhow!("frozen permission ceiling is invalid: {error}"))
}

pub(crate) fn narrower_permission_mode(
    frozen: crate::permission::PermissionMode,
    current: crate::permission::PermissionMode,
) -> crate::permission::PermissionMode {
    if current.restrictiveness_rank() < frozen.restrictiveness_rank() {
        current
    } else {
        frozen
    }
}

fn bind_rho_capabilities(
    definition: &AgentDefinition,
    tools: &ToolPolicy,
    invocation: &AgentInvocation,
) -> anyhow::Result<AgentCapabilities> {
    let mut capabilities = invocation.available_tools.clone();
    if matches!(invocation.role, AgentRole::Delegated | AgentRole::Workflow) {
        // Keep questionnaire when the host offers it. The executor strips it
        // before bind when no parent bridge can answer.
        capabilities.remove(&ToolCapability::Agent);
        capabilities.remove(&ToolCapability::Agents);
        // A workflow run's agent nodes are agents too, which would take
        // capacity outside the budget and job tree of the session that
        // started this child (#1658).
        capabilities.remove(&ToolCapability::Workflow);
        // The advisor reviews the root session. A child run has its own
        // session and nothing to review.
        capabilities.remove(&ToolCapability::Advisor);
    }
    if invocation.role == AgentRole::Workflow {
        for capability in [
            ToolCapability::Advisor,
            ToolCapability::Agent,
            ToolCapability::Agents,
            ToolCapability::Questionnaire,
            ToolCapability::Rho,
            ToolCapability::Workflow,
        ] {
            capabilities.remove(&capability);
        }
    }

    match tools {
        ToolPolicy::All => {
            capabilities.remove(&ToolCapability::Shell);
            Ok(capabilities)
        }
        ToolPolicy::Allow(requested) => {
            let mut resolved = crate::agent::ToolCapabilitySet::new();
            let mut unavailable = Vec::new();
            for tool in requested {
                if tool == &ToolCapability::Shell {
                    let shell = if capabilities.contains(&ToolCapability::Bash) {
                        Some(ToolCapability::Bash)
                    } else if capabilities.contains(&ToolCapability::Powershell) {
                        Some(ToolCapability::Powershell)
                    } else {
                        None
                    };
                    if let Some(shell) = shell {
                        resolved.insert(shell);
                    } else {
                        unavailable.push(tool.to_string());
                    }
                } else if capabilities.contains(tool) {
                    resolved.insert(tool.clone());
                } else if may_omit_unavailable_tool(tool, invocation.role) {
                    // Role and host gates strip some built-ins for this launch.
                    // Definitions may still list them for other invocations.
                } else {
                    unavailable.push(tool.to_string());
                }
            }
            if !unavailable.is_empty() {
                anyhow::bail!(
                    "agent '{}': requested tools are unavailable for {:?}: {}",
                    definition.id,
                    invocation.role,
                    unavailable.join(", ")
                );
            }
            Ok(AgentCapabilities::new(resolved))
        }
    }
}

/// Built-ins that a definition may list even when this launch cannot offer them.
///
/// Host and role policy remove these before bind (no parent questionnaire bridge,
/// no nested agents, workflow isolation). Soft-omit keeps the allowlist valid so
/// the same definition still binds when those tools are present.
fn may_omit_unavailable_tool(tool: &ToolCapability, role: AgentRole) -> bool {
    match tool {
        // Only a session whose client draws A2UI surfaces offers `ui`, and
        // only a daemon root session offers the pull request and browser
        // tools.
        ToolCapability::Questionnaire
        | ToolCapability::Ui
        | ToolCapability::PullRequests
        | ToolCapability::Browser => true,
        ToolCapability::Agent
        | ToolCapability::Agents
        | ToolCapability::Advisor
        | ToolCapability::Workflow => matches!(role, AgentRole::Delegated | AgentRole::Workflow),
        ToolCapability::Rho => matches!(role, AgentRole::Workflow),
        _ => false,
    }
}

/// The config a fresh launch of `definition` would run with on top of
/// `host_config`: its effective model policy and reasoning (its configured
/// entry, else the file's) applied, as startup does after
/// CLI overrides. External-runtime and failing definitions keep `host_config`.
pub(crate) fn relaunch_config(definition: &AgentDefinition, host_config: &Config) -> Config {
    let AgentRuntimeSpec::Rho {
        model, reasoning, ..
    } = &definition.runtime
    else {
        return host_config.clone();
    };
    let Ok(configured) = crate::agent::configured_model(definition, &host_config.internal_agents)
    else {
        return host_config.clone();
    };
    let (model, reasoning) =
        crate::agent::effective_rho_model(model, *reasoning, configured.as_ref());
    bind_rho_config(
        definition.id.as_str(),
        model,
        reasoning,
        host_config,
        /*model_override*/ None,
        &crate::credential_store::AppCredentialStore,
    )
    .unwrap_or_else(|_| host_config.clone())
}

/// Moves `config` onto the model a frozen workflow agent froze, over its
/// conversation model; leaves it unset when the two name no whole model.
fn run_frozen_model(frozen: &crate::workflow::ResolvedAgent, config: &mut Config) {
    let current = config.conversation_model.as_ref();
    let (Some(provider), Some(model)) = (
        frozen
            .provider
            .clone()
            .or(current.map(|c| c.provider.clone())),
        frozen.model.clone().or(current.map(|c| c.model.clone())),
    ) else {
        return;
    };
    let auth = frozen
        .auth_profile
        .clone()
        .or(current.map(|c| c.auth.clone()))
        .unwrap_or_else(|| crate::config::provider_default_auth(&provider));
    config.run_conversation_on(provider, model, auth);
}

fn bind_rho_config(
    agent_id: &str,
    model: &ModelPolicy,
    reasoning: Option<ReasoningLevel>,
    host_config: &Config,
    model_override: Option<ModelOverride<'_>>,
    store: &dyn CredentialStore,
) -> anyhow::Result<Config> {
    let mut config = match model_override {
        Some(reference) => model_override::bind_config(agent_id, reference, host_config, store)?,
        None => {
            let mut config = host_config.clone();
            apply_rho_model_policy(agent_id, model, &mut config, store)?;
            config
        }
    };
    if let Some(reasoning) = reasoning {
        config.reasoning = reasoning;
    }
    Ok(config)
}

/// Settles fast mode for a bound Rho agent.
///
/// Delegated and workflow runs use exactly the agent's `fast` value, so the
/// parent's `/fast` never leaks into children. Roots keep the user's saved
/// preference and `fast: true` can only turn it on. An explicit request must
/// be servable by the bound provider, model, and auth. `model` is the agent's
/// effective policy (its configured entry, else the file) and supplies only
/// `fast`, including when a per-call selection chose the provider and model.
fn apply_fast_mode(
    agent_id: &AgentId,
    model: &ModelPolicy,
    role: AgentRole,
    config: &mut Config,
) -> anyhow::Result<()> {
    let fast = model.selection().is_some_and(|selection| selection.fast);
    if fast {
        // The TUI's root binds before a model is set up; it names none.
        let (provider, model, auth) = config
            .conversation_model
            .as_ref()
            .map_or(("", "", ""), |chosen| {
                (&*chosen.provider, &*chosen.model, &*chosen.auth)
            });
        if !rho_providers::providers::fast_mode::supports_fast_mode(provider, model, auth) {
            anyhow::bail!(
                "agent '{agent_id}': fast mode is not available for {provider}/{model} with auth '{auth}'"
            );
        }
    }
    config.fast_mode = match role {
        AgentRole::Delegated | AgentRole::Workflow => fast,
        AgentRole::InteractiveRoot | AgentRole::DaemonRoot | AgentRole::AutomationRoot => {
            config.fast_mode || fast
        }
    };
    Ok(())
}

/// Applies an agent's Rho model policy onto a host config clone.
fn apply_rho_model_policy(
    agent_id: &str,
    model: &ModelPolicy,
    config: &mut Config,
    store: &dyn CredentialStore,
) -> anyhow::Result<()> {
    match model {
        ModelPolicy::Inherit => Ok(()),
        ModelPolicy::Prefer(selection)
        | ModelPolicy::Require(selection)
        | ModelPolicy::Select(selection) => {
            // Resolve before provider or model-specific handling so all
            // downstream code sees the concrete target.
            let resolved = config
                .model_aliases
                .resolve(&selection.model)
                .map_err(|error| anyhow::anyhow!("agent '{agent_id}': {error}"))?;
            match (&selection.provider, &resolved.provider, &resolved.alias) {
                (Some(pinned), Some(alias_provider), Some(_)) if pinned != alias_provider => {
                    anyhow::bail!(
                        "agent '{agent_id}': model alias '{}' resolves to provider '{alias_provider}', which conflicts with the agent's provider '{pinned}'",
                        selection.model,
                    );
                }
                _ => {}
            }
            let provider = resolved.provider.or_else(|| selection.provider.clone());
            let bound = bound_provider_auth(
                agent_id,
                config.conversation_model.as_ref(),
                provider.as_deref(),
                selection.auth.as_deref(),
                store,
            )?;
            // A model pin with no provider, on a host with no model set up,
            // names no model; binding refuses it unless it is the TUI's.
            let Some(BoundProviderAuth {
                provider,
                auth,
                auth_origin,
            }) = bound
            else {
                return Ok(());
            };
            // Config load and CLI overrides already refused a decision-model
            // host; a pin replaces the provider after both.
            crate::config::ensure_serves_chat(&provider)
                .map_err(|error| anyhow::anyhow!("agent '{agent_id}': {error}"))?;
            config.conversation_model = Some(ConversationModel {
                provider,
                model: resolved.model,
                auth,
                auth_origin,
                alias: resolved.alias,
            });
            Ok(())
        }
    }
}

/// The provider and auth a bound agent runs on, its model aside.
struct BoundProviderAuth {
    provider: String,
    auth: String,
    auth_origin: AuthOrigin,
}

/// Applies optional provider/auth pins from an agent definition over the
/// host's conversation model, `host`; `None` when neither names a provider.
///
/// - Explicit `auth` wins and must resolve to a known profile. When `provider` is
///   also set, it must accept that auth.
/// - Provider without `auth` keeps compatible host auth; otherwise it selects
///   an available target-provider login using the catalog's preference order,
///   falling back to the provider default when none is available.
/// - Auth without `provider` sets both from the auth profile.
fn bound_provider_auth(
    agent_id: &str,
    host: Option<&ConversationModel>,
    provider: Option<&str>,
    auth: Option<&str>,
    store: &dyn CredentialStore,
) -> anyhow::Result<Option<BoundProviderAuth>> {
    use rho_providers::provider::{
        legacy_provider_alias, resolve_auth_mode, resolve_profile_exact,
        resolve_provider_reference_with_credentials,
    };

    let chosen = |provider: &str, auth: &str| BoundProviderAuth {
        provider: provider.to_string(),
        auth: auth.to_string(),
        auth_origin: AuthOrigin::Configured,
    };
    match (provider, auth) {
        (None, None) => Ok(host.map(|host| BoundProviderAuth {
            provider: host.provider.clone(),
            auth: host.auth.clone(),
            auth_origin: host.auth_origin,
        })),
        (None, Some(auth)) => {
            let (descriptor, mode) = resolve_auth_mode(auth).ok_or_else(|| {
                anyhow::anyhow!("agent '{agent_id}': unknown auth profile '{auth}'")
            })?;
            Ok(Some(chosen(descriptor.name, mode.id)))
        }
        (Some(provider), None) => {
            // Only canonical references can inherit host auth. Legacy aliases
            // keep their fixed auth through the credential-aware resolver below.
            if let Some((host, (_, host_mode))) = host
                .and_then(|host| Some((host, resolve_auth_mode(&host.auth)?)))
                .filter(|_| legacy_provider_alias(provider).is_none())
            {
                if let Ok(profile) = resolve_profile_exact(provider, host_mode.id) {
                    return Ok(Some(BoundProviderAuth {
                        provider: profile.provider_name().to_string(),
                        auth: profile.auth_id().to_string(),
                        auth_origin: host.auth_origin,
                    }));
                }
            }
            // A retired name such as `xai-oauth` chose its auth. Otherwise
            // it is picked with credentials now; a session settles it again.
            let profile = resolve_provider_reference_with_credentials(provider, store)
                .map_err(|error| bind_profile_error(agent_id, provider, None, error))?;
            Ok(Some(BoundProviderAuth {
                provider: profile.provider_name().to_string(),
                auth: profile.auth_id().to_string(),
                auth_origin: if legacy_provider_alias(provider).is_some() {
                    AuthOrigin::Configured
                } else {
                    AuthOrigin::Inferred
                },
            }))
        }
        (Some(provider), Some(auth)) => {
            let profile = resolve_profile_exact(provider, auth)
                .map_err(|error| bind_profile_error(agent_id, provider, Some(auth), error))?;
            Ok(Some(chosen(profile.provider_name(), profile.auth_id())))
        }
    }
}

fn bind_profile_error(
    agent_id: &str,
    provider: &str,
    auth: Option<&str>,
    error: rho_providers::provider::ProfileResolutionError,
) -> anyhow::Error {
    match auth {
        Some(auth) => {
            anyhow::anyhow!("agent '{agent_id}': provider '{provider}' auth '{auth}': {error}")
        }
        None => anyhow::anyhow!("agent '{agent_id}': provider '{provider}': {error}"),
    }
}

/// Why a frozen agent planned for a runtime rho no longer ships cannot run.
/// Workflow recheck reports it before verifying the plan's executables, and
/// binding reports it again for any path that skipped the recheck.
pub(crate) fn retired_runtime_refusal(frozen: &crate::workflow::ResolvedAgent) -> anyhow::Error {
    anyhow::anyhow!(
        "frozen agent '{}' was planned for the retired {} runtime; plan the workflow again",
        frozen.agent_id,
        frozen.runtime
    )
}

#[cfg(test)]
#[path = "agent_binding_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "agent_binding_runtime_options_tests.rs"]
mod runtime_options_tests;
