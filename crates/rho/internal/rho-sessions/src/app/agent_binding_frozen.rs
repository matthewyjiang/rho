//! Binds the agent a workflow plan froze.

use std::sync::Arc;

use super::{
    acp::{frozen_antigravity_runtime, frozen_devin_runtime, frozen_kiro_runtime},
    remove_tools_beyond, AgentBinder, AgentRole, BoundAgent, BoundRuntime,
};
use crate::{
    agent::{
        AgentCapabilities, AgentDefinition, AgentFingerprint, AgentId, AgentRuntimeSpec, RhoTools,
        SessionModel, StarterHears, ToolCapability,
    },
    config::Config,
};
use rho_other_agents::prompt_policy::PromptPolicy;

impl AgentBinder {
    /// Rebuilds a launch object only from metadata stored in a frozen graph.
    ///
    /// This path does not discover, open, or bind an agent definition. Current
    /// config supplies credentials and can narrow permission mode, but every
    /// provider, model, prompt, capability, and step choice comes from `frozen`.
    pub(crate) fn bind_frozen(
        frozen: &rho_workflow::ResolvedAgent,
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
            compact_when_quiet: false,
        });
        let runtime = match frozen.runtime {
            rho_workflow::AgentRuntime::Rho => {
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
            rho_workflow::AgentRuntime::Antigravity => {
                frozen_antigravity_runtime(frozen, permission_mode)?
            }
            rho_workflow::AgentRuntime::Devin => frozen_devin_runtime(frozen, permission_mode)?,
            rho_workflow::AgentRuntime::Kiro => frozen_kiro_runtime(frozen, permission_mode)?,
            rho_workflow::AgentRuntime::RetiredCursor => {
                return Err(retired_runtime_refusal(frozen))
            }
            rho_workflow::AgentRuntime::ClaudeCli => {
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
                    rho_tools: RhoTools::Every,
                    inherit_claude_config: false,
                    permission_mode,
                    max_turns: frozen.step_limit,
                    reasoning: rho_other_agents::claude_runtime::fence::require_claude_reasoning(
                        reasoning,
                    )
                    .map_err(|error| anyhow::anyhow!("agent '{}': {error}", frozen.agent_id))?,
                    options: frozen.options.clone().into(),
                }
            }
        };
        Ok(BoundAgent {
            origin: None,
            role: AgentRole::Workflow,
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
    frozen: &rho_workflow::ResolvedAgent,
    current_tools: &AgentCapabilities,
) -> AgentCapabilities {
    let planned = frozen
        .capabilities
        .iter()
        .cloned()
        .map(ToolCapability::parse);
    let mut capabilities = AgentCapabilities::new(
        planned
            .filter(|tool| current_tools.contains(tool))
            .collect(),
    );
    remove_tools_beyond(AgentRole::Workflow, &mut capabilities);
    capabilities
}

fn parse_permission_mode(
    value: &str,
) -> anyhow::Result<rho_other_agents::permission::PermissionMode> {
    value
        .parse()
        .map_err(|error| anyhow::anyhow!("frozen permission ceiling is invalid: {error}"))
}

pub(crate) fn narrower_permission_mode(
    frozen: rho_other_agents::permission::PermissionMode,
    current: rho_other_agents::permission::PermissionMode,
) -> rho_other_agents::permission::PermissionMode {
    if current.restrictiveness_rank() < frozen.restrictiveness_rank() {
        current
    } else {
        frozen
    }
}

/// Moves `config` onto the model a frozen workflow agent froze, over its
/// conversation model; leaves it unset when the two name no whole model.
fn run_frozen_model(frozen: &rho_workflow::ResolvedAgent, config: &mut Config) {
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

/// Why a frozen agent planned for a runtime rho no longer ships cannot run.
/// Workflow recheck reports it before verifying the plan's executables, and
/// binding reports it again for any path that skipped the recheck.
pub(crate) fn retired_runtime_refusal(frozen: &rho_workflow::ResolvedAgent) -> anyhow::Error {
    anyhow::anyhow!(
        "frozen agent '{}' was planned for the retired {} runtime; plan the workflow again",
        frozen.agent_id,
        frozen.runtime
    )
}
