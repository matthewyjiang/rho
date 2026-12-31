use std::sync::Arc;

use rho_providers::credentials::CredentialStore;

use crate::{
    agent::{
        child_on_runtime, on_runtime, AgentCapabilities, AgentDefinition, AgentFingerprint,
        AgentId, AgentRuntimeSpec, ModelPolicy, OnRuntime, ReasoningLevel, RhoTools, SessionAge,
        StandIn, StarterHears, ToolCapability, ToolPolicy,
    },
    config::{provider_auths_with_credentials, AuthOrigin, Config, ConversationModel},
};
use rho_other_agents::acp_runtime::person::Attendance;
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::prompt_policy::PromptPolicy;
use rho_other_agents::runtime_options::RuntimeOptions;

#[path = "agent_binding_acp.rs"]
mod acp;
use acp::{bind_antigravity_runtime, bind_devin_runtime, bind_kiro_runtime};
#[path = "agent_binding_child.rs"]
mod child;
pub(super) use child::BoundChild;
use child::{ChildRefused, WhyRefused};
#[path = "agent_binding_claude.rs"]
mod claude;
use claude::bind_claude_runtime;
#[path = "agent_binding_running_model.rs"]
mod running_model;
pub use running_model::{ExternalModel, RunningModel};
/// The daemon's names for them, which it uses for Claude Code alone.
pub use running_model::{ExternalModel as ClaudeModel, RunningModel as RunningClaudeModel};
#[path = "agent_binding_frozen.rs"]
mod frozen;
pub(crate) use frozen::{narrower_permission_mode, retired_runtime_refusal};
#[path = "agent_binding_model_override.rs"]
mod model_override;
pub(crate) use model_override::ModelOverride;
#[path = "agent_binding_runtime.rs"]
mod runtime;
#[path = "agent_binding_settlement.rs"]
pub mod settlement;
pub use runtime::{BoundRuntime, CapacityClass};
#[path = "agent_binding_cli_sessions.rs"]
mod cli_sessions;
pub(in crate::app) use cli_sessions::Launch;
pub use cli_sessions::{CliRunInputs, ExternalAgent};
pub use cli_sessions::{ExternalLaunch, ResumedInstructions, SessionInstructions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentRole {
    InteractiveRoot,
    /// The root of a daemon session: an interactive root that an agent on
    /// an external runtime (Claude Code, Antigravity, Devin, Kiro) may run
    /// too, since the daemon runs its turns one ACP process each.
    DaemonRoot,
    AutomationRoot,
    Delegated,
    Workflow,
}

/// The session that starts a delegated run, as [`AgentBinder::bind_child`]
/// reads it.
pub(super) struct Starter<'a> {
    pub(super) runtime: AgentRuntime,
    /// Whether it can ask a person.
    pub(super) attendance: Attendance,
    /// What it runs on, on Claude Code or Antigravity.
    pub(super) external_model: &'a ExternalModel,
}

#[derive(Clone, Debug)]
pub struct AgentInvocation {
    pub role: AgentRole,
    pub available_tools: AgentCapabilities,
}

/// Which of a root session's built-in tools its launch keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchTools {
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
    pub fn from_flags(no_tools: bool, no_subagents: bool) -> Self {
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
pub fn root_host_tools(config: &Config, launch: LaunchTools) -> AgentCapabilities {
    let subagents = match launch {
        LaunchTools::None => return AgentCapabilities::default(),
        LaunchTools::All => config.enable_subagents,
        LaunchTools::NoSubagents => false,
    };
    let mut tools = AgentCapabilities::all_host_tools();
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

#[derive(Clone, Debug)]
pub struct BoundAgent {
    /// Where the catalog entry of its id came from as it was bound, whatever
    /// instructions a saved session keeps; `None` when no catalog was read.
    pub origin: Option<crate::agent::AgentOrigin>,
    role: AgentRole,
    definition: Arc<AgentDefinition>,
    fingerprint: AgentFingerprint,
    runtime: BoundRuntime,
    step_limit: u64,
}

impl BoundAgent {
    pub fn builtin_lead(&self) -> bool {
        self.id().as_str() == crate::agent::LEAD_AGENT_ID
            && self.origin == Some(crate::agent::AgentOrigin::BuiltIn)
    }

    pub fn id(&self) -> &AgentId {
        &self.definition.id
    }

    pub(crate) fn fingerprint(&self) -> AgentFingerprint {
        self.fingerprint
    }

    pub fn definition(&self) -> &AgentDefinition {
        &self.definition
    }

    /// What a session bound as this agent saves of it: its id, its bound
    /// fingerprint, which a frozen binding takes from the plan rather than
    /// its stand-in definition (see `NodeSession::find`), and the
    /// instructions it runs with.
    pub fn saved(&self) -> crate::session::SavedAgent {
        crate::session::SavedAgent {
            id: self.id().as_str().to_owned(),
            fingerprint: self.fingerprint.to_string(),
            prompt: Some(self.definition.prompt.clone()),
        }
    }

    /// This agent with `prompt` as its instructions; its tools, model and
    /// runtime stay as they were bound.
    pub fn with_prompt(&self, prompt: PromptPolicy) -> Self {
        let definition = AgentDefinition {
            prompt,
            ..(*self.definition).clone()
        };
        Self {
            fingerprint: definition.fingerprint(),
            definition: Arc::new(definition),
            ..self.clone()
        }
    }

    /// What it was bound to run as.
    pub(super) fn role(&self) -> AgentRole {
        self.role
    }

    pub fn runtime(&self) -> &BoundRuntime {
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
            | BoundRuntime::Devin { options, .. }
            | BoundRuntime::Kiro { options, .. } => Some(options),
        }
    }

    /// Rho-bound config. Claude-cli agents have no Rho provider/model config.
    pub fn rho_config(&self) -> Option<&Config> {
        match &self.runtime {
            BoundRuntime::Rho { config, .. } => Some(config.as_ref()),
            BoundRuntime::ClaudeCli { .. }
            | BoundRuntime::Antigravity { .. }
            | BoundRuntime::Devin { .. }
            | BoundRuntime::Kiro { .. } => None,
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
            | BoundRuntime::Devin { model, .. }
            | BoundRuntime::Kiro { model, .. } => PromptModel::ExternalCli {
                runtime: self.runtime.runtime(),
                requested: model.clone(),
                resolved: None,
            },
        })
    }

    /// Rho-bound capabilities. Claude-cli agents do not bind host tools.
    pub fn rho_capabilities(&self) -> Option<&AgentCapabilities> {
        match &self.runtime {
            BoundRuntime::Rho { capabilities, .. } => Some(capabilities),
            BoundRuntime::ClaudeCli { .. }
            | BoundRuntime::Antigravity { .. }
            | BoundRuntime::Devin { .. }
            | BoundRuntime::Kiro { .. } => None,
        }
    }

    pub(crate) fn step_limit(&self) -> u64 {
        self.step_limit
    }

    pub fn prompt(&self) -> &PromptPolicy {
        &self.definition.prompt
    }

    /// Identity stamped onto `result.json` at the Starting boundary.
    ///
    /// Reasoning is what bind settled on. Claude inherit is `None`.
    pub fn artifact_identity(&self) -> rho_other_agents::run_artifacts::RunArtifactIdentity {
        match self.runtime() {
            BoundRuntime::ClaudeCli {
                model, reasoning, ..
            } => rho_other_agents::run_artifacts::RunArtifactIdentity {
                agent_id: self.id().to_string(),
                agent_fingerprint: self.fingerprint().to_string(),
                provider: rho_other_agents::agent_runtime::AgentRuntime::ClaudeCli
                    .model_provider()
                    .expect("an agent's runtime names its models")
                    .into(),
                // `None` means no model pin; Claude Code chooses.
                model: model.clone(),
                runtime: rho_other_agents::agent_runtime::AgentRuntime::ClaudeCli,
                reasoning: *reasoning,
            },
            BoundRuntime::Rho { config, .. } => {
                rho_other_agents::run_artifacts::RunArtifactIdentity {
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
                    runtime: rho_other_agents::agent_runtime::AgentRuntime::Rho,
                    reasoning: Some(config.reasoning),
                }
            }
            BoundRuntime::Antigravity { model, .. }
            | BoundRuntime::Devin { model, .. }
            | BoundRuntime::Kiro { model, .. } => {
                let runtime = self.runtime.runtime();
                rho_other_agents::run_artifacts::RunArtifactIdentity {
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

pub struct AgentBinder;

impl AgentBinder {
    pub fn bind(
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
    pub fn bind_with_credentials(
        definition: Arc<AgentDefinition>,
        invocation: AgentInvocation,
        host_config: &Config,
        model_override: Option<ModelOverride<'_>>,
        store: &dyn CredentialStore,
    ) -> anyhow::Result<BoundAgent> {
        if model_override.is_some()
            && definition.runtime.runtime() != rho_other_agents::agent_runtime::AgentRuntime::Rho
        {
            anyhow::bail!(
                "agent '{}': per-call model overrides require runtime rho, not {}",
                definition.id,
                definition.runtime.runtime()
            );
        }
        check_role(&definition, invocation.role)?;
        let fingerprint = definition.fingerprint();
        // Only Rho agents take a configured `[internal_agents.<id>]` entry; an
        // entry for any other runtime fails here instead of being ignored.
        let configured = crate::agent::configured_model_to_run(&definition, host_config, store)?;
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
                    invocation.role,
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
                    capabilities: bind_rho_capabilities(&definition, tools, &invocation),
                    config: Box::new(config),
                }
            }
            AgentRuntimeSpec::ClaudeCli(config) => bind_claude_runtime(
                &definition,
                config,
                RhoTools::Every,
                &invocation,
                host_config,
            )?,
            AgentRuntimeSpec::Antigravity(config) => bind_antigravity_runtime(
                &definition,
                config,
                RhoTools::Every,
                &invocation,
                host_config,
            )?,
            AgentRuntimeSpec::Devin(config) => {
                bind_devin_runtime(&definition, config, &invocation, host_config)?
            }
            AgentRuntimeSpec::Kiro(config) => {
                bind_kiro_runtime(&definition, config, &invocation, host_config)?
            }
        };
        Ok(BoundAgent {
            origin: None,
            role: invocation.role,
            definition,
            fingerprint,
            runtime,
            step_limit: crate::sdk_config::run_step_limit().get() as u64,
        })
    }

    /// Binds `definition` as the root of a daemon session of `age` on
    /// `runtime`: as
    /// it is on its own, or, an agent of rho's on Claude Code, with what
    /// [`on_runtime`] derives, which only the bound runtime shows. Fails with
    /// [`CannotRunOn`](crate::agent::CannotRunOn) when the runtime can't run
    /// it.
    pub fn bind_session(
        definition: Arc<AgentDefinition>,
        (runtime, age): (AgentRuntime, SessionAge),
        available_tools: AgentCapabilities,
        host_config: &Config,
        store: &dyn CredentialStore,
    ) -> anyhow::Result<BoundAgent> {
        let invocation = AgentInvocation {
            role: AgentRole::DaemonRoot,
            available_tools,
        };
        let on = on_runtime(&definition, runtime, &host_config.internal_agents, age)?;
        Self::bind_on(on, definition, invocation, host_config, store)
    }

    /// Binds `definition` for a run the `agent` tool starts from `starter`,
    /// on its runtime and model, unless the definition names a model or
    /// another runtime. Fails with [`ChildRefused`] where that can't run it
    /// in `host_config`'s permission mode.
    pub(super) fn bind_child(
        definition: Arc<AgentDefinition>,
        starter: Starter<'_>,
        host_config: &Config,
        store: &dyn CredentialStore,
    ) -> anyhow::Result<BoundChild> {
        let mode = host_config.permission_mode;
        let refused = |why| ChildRefused {
            agent: definition.id.clone(),
            runtime: starter.runtime,
            why,
        };
        let on = child_on_runtime(&definition, starter.runtime, &host_config.internal_agents)
            .map_err(|why| refused(WhyRefused::Agent(why)))?;
        let goes_without = match &on {
            OnRuntime::AsDefined => Vec::new(),
            OnRuntime::StandIn(stand_in) => {
                child::hold(stand_in, mode, starter.attendance)
                    .map_err(|why| refused(WhyRefused::Mode(mode, why)))?;
                child::goes_without(stand_in, mode)
            }
        };
        let invocation = AgentInvocation {
            role: AgentRole::Delegated,
            // `web_search` is gated after bind against the agent's model.
            available_tools: AgentCapabilities::all_host_tools(),
        };
        let mut bound = Self::bind_on(on, definition, invocation, host_config, store)?;
        if starter.runtime == bound.runtime.runtime() {
            starter.external_model.lend_to(&mut bound.runtime);
        }
        Ok(BoundChild {
            bound,
            goes_without,
        })
    }

    fn bind_on(
        on: OnRuntime,
        definition: Arc<AgentDefinition>,
        invocation: AgentInvocation,
        host_config: &Config,
        store: &dyn CredentialStore,
    ) -> anyhow::Result<BoundAgent> {
        match on {
            OnRuntime::AsDefined => Self::bind_with_credentials(
                definition,
                invocation,
                host_config,
                /*model_override*/ None,
                store,
            ),
            OnRuntime::StandIn(StandIn {
                runtime, listed, ..
            }) => {
                check_role(&definition, invocation.role)?;
                let rho_tools = RhoTools::Listed(listed);
                let runtime = match &runtime {
                    AgentRuntimeSpec::ClaudeCli(config) => bind_claude_runtime(
                        &definition,
                        config,
                        rho_tools,
                        &invocation,
                        host_config,
                    )?,
                    AgentRuntimeSpec::Antigravity(config) => bind_antigravity_runtime(
                        &definition,
                        config,
                        rho_tools,
                        &invocation,
                        host_config,
                    )?,
                    AgentRuntimeSpec::Rho { .. }
                    | AgentRuntimeSpec::Devin(_)
                    | AgentRuntimeSpec::Kiro(_) => {
                        unreachable!("no agent of rho's has a stand-in there")
                    }
                };
                Ok(BoundAgent {
                    origin: None,
                    role: invocation.role,
                    fingerprint: definition.fingerprint(),
                    runtime,
                    definition,
                    step_limit: crate::sdk_config::run_step_limit().get() as u64,
                })
            }
        }
    }
}

/// Refuses `definition` in a `role` it can't have.
fn check_role(definition: &AgentDefinition, role: AgentRole) -> anyhow::Result<()> {
    // A runtime's session agent runs daemon sessions alone, so a caller
    // that named a user's agent of that id before rho reserved it fails
    // here rather than run the built-in one.
    if let Some(runtime) = crate::agent::session_agent_runtime(definition.id.as_str()) {
        if role != AgentRole::DaemonRoot {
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
    match (definition.starter_hears, role) {
        (StarterHears::Reports, AgentRole::Delegated | AgentRole::Workflow) => anyhow::bail!(
            "agent '{}' reports to the session that starts it, so it runs only as a session; start it with the sessions tool",
            definition.id
        ),
        (StarterHears::Reports, AgentRole::InteractiveRoot | AgentRole::DaemonRoot | AgentRole::AutomationRoot)
        | (StarterHears::TurnEnds, _) => {}
    }
    Ok(())
}

/// Takes out of `capabilities` the tools that can't work in a run of `role`,
/// or would escape what holds it.
pub(super) fn remove_tools_beyond(role: AgentRole, capabilities: &mut AgentCapabilities) {
    match role {
        AgentRole::InteractiveRoot | AgentRole::DaemonRoot | AgentRole::AutomationRoot => return,
        AgentRole::Delegated => {}
        // A node has no parent session to answer for it.
        AgentRole::Workflow => capabilities.remove(&ToolCapability::Questionnaire),
    }
    for tool in [
        // A workflow run's agent nodes are agents too, which would take
        // capacity outside the budget and job tree of the session that
        // started this child (#1658).
        ToolCapability::Agent,
        ToolCapability::Agents,
        ToolCapability::Workflow,
        // It reviews the root session.
        ToolCapability::Advisor,
        // The daemon gives them to the sessions it runs, not to their
        // children.
        ToolCapability::Browser,
        ToolCapability::PullRequests,
        ToolCapability::Triggers,
        ToolCapability::Ui,
    ] {
        capabilities.remove(&tool);
    }
}

fn bind_rho_capabilities(
    definition: &AgentDefinition,
    tools: &ToolPolicy,
    invocation: &AgentInvocation,
) -> AgentCapabilities {
    let mut capabilities = invocation.available_tools.clone();
    remove_tools_beyond(invocation.role, &mut capabilities);

    match tools {
        ToolPolicy::All => {
            capabilities.remove(&ToolCapability::Shell);
            capabilities
        }
        ToolPolicy::Allow(requested) => {
            // The list is a limit: what this session can't have is left out.
            let mut resolved = crate::agent::ToolCapabilitySet::new();
            let mut left_out = Vec::new();
            for tool in requested {
                match capabilities.granted(tool) {
                    Some(tool) => {
                        resolved.insert(tool);
                    }
                    None => left_out.push(tool.as_str()),
                }
            }
            if !left_out.is_empty() {
                tracing::info!(target: "rho_coding_agent::app::agent_binding",
                    agent = %definition.id,
                    role = ?invocation.role,
                    tools = left_out.join(", "),
                    "left out tools the agent lists but this session can't have"
                );
            }
            AgentCapabilities::new(resolved)
        }
    }
}

/// The config a fresh launch of `definition` would run with on top of
/// `host_config`: its effective model policy and reasoning (its configured
/// entry, else the file's) applied, as startup does after
/// CLI overrides. External-runtime and failing definitions keep `host_config`.
pub fn relaunch_config(definition: &AgentDefinition, host_config: &Config) -> Config {
    let AgentRuntimeSpec::Rho {
        model, reasoning, ..
    } = &definition.runtime
    else {
        return host_config.clone();
    };
    let store = &crate::credential_store::AppCredentialStore;
    let Ok(configured) = crate::agent::configured_model_to_run(definition, host_config, store)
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
        AgentRole::InteractiveRoot,
        store,
    )
    .unwrap_or_else(|_| host_config.clone())
}

fn bind_rho_config(
    agent_id: &str,
    model: &ModelPolicy,
    reasoning: Option<ReasoningLevel>,
    host_config: &Config,
    model_override: Option<ModelOverride<'_>>,
    role: AgentRole,
    store: &dyn CredentialStore,
) -> anyhow::Result<Config> {
    let mut config = match model_override {
        Some(reference) => model_override::bind_config(agent_id, reference, host_config, store)?,
        None => {
            let mut config = host_config.clone();
            apply_rho_model_policy(agent_id, model, &mut config, role, store)?;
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
    role: AgentRole,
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
                config,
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
            let mut chosen = ConversationModel {
                provider,
                model: resolved.model,
                auth,
                auth_origin,
                alias: resolved.alias,
            };
            if chosen.auth_origin == AuthOrigin::Inferred {
                let available = provider_auths_with_credentials(&chosen.provider, store);
                match role {
                    AgentRole::Delegated => chosen.settle_parents_auth(&available),
                    // No parent: a filled-in auth is only the default.
                    AgentRole::InteractiveRoot
                    | AgentRole::DaemonRoot
                    | AgentRole::AutomationRoot
                    | AgentRole::Workflow => chosen.settle_inferred_auth(&available),
                }
            }
            config.conversation_model = Some(chosen);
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
/// host's conversation model in `config`; `None` when neither names a
/// provider.
///
/// - Explicit `auth` wins and must resolve to a known profile. When `provider` is
///   also set, it must accept that auth.
/// - Provider without `auth` keeps compatible host auth, or takes the auth
///   `config` names for it when that has credentials; otherwise it selects an
///   available target-provider login using the catalog's preference order,
///   falling back to the provider default when none is available.
/// - Auth without `provider` sets both from the auth profile.
fn bound_provider_auth(
    agent_id: &str,
    config: &Config,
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
    let host = config.conversation_model.as_ref();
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
            let named = config.named_auth(provider).filter(|auth| {
                rho_providers::credentials::auth_has_credentials(store, auth).unwrap_or(false)
            });
            if let Some(named) = named {
                return Ok(Some(chosen(provider, named)));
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

#[cfg(test)]
#[path = "agent_binding_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "agent_binding_runtime_options_tests.rs"]
mod runtime_options_tests;
