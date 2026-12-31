//! Bind the Claude Code runtime (`runtime: claude-cli`).
//!
//! It runs as a delegated child, a workflow node or a daemon session's
//! root, takes a pass-through model and reasoning, and snapshots the host's
//! permission mode and the shared step budget.

use crate::{
    agent::{AgentDefinition, RhoTools},
    config::Config,
};

use super::{AgentInvocation, AgentRole, BoundRuntime, ReasoningLevel};

/// The model and effort a Claude Code session runs on, each Claude's own
/// default when `None`. The agents it starts run on them too, unless they
/// name their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaudeModel {
    pub model: Option<String>,
    pub effort: Option<ReasoningLevel>,
}

impl ClaudeModel {
    /// Runs `child` on this model, unless it names one, and at this effort,
    /// unless it names one of those.
    pub(super) fn lend_to(&self, child: &mut BoundRuntime) {
        if let BoundRuntime::ClaudeCli {
            model: model @ None,
            reasoning,
            ..
        } = child
        {
            model.clone_from(&self.model);
            *reasoning = reasoning.or(self.effort);
        }
    }
}

/// Binds `definition` with `config`, its own or what stands in for it, and
/// `rho_tools`.
pub(super) fn bind_claude_runtime(
    definition: &AgentDefinition,
    config: &crate::agent::ClaudeAgentConfig,
    rho_tools: RhoTools,
    invocation: &AgentInvocation,
    host_config: &Config,
) -> anyhow::Result<BoundRuntime> {
    match invocation.role {
        AgentRole::Delegated | AgentRole::Workflow | AgentRole::DaemonRoot => {}
        AgentRole::InteractiveRoot | AgentRole::AutomationRoot => {
            anyhow::bail!(
                "agent '{}': runtime claude-cli runs through the agent tool or as a daemon session, not as an interactive or automation root",
                definition.id
            );
        }
    }

    // Defense in depth: parse already rejects these, but constructed configs
    // (tests, future loaders) must not slip past bind.
    if let Some(model) = &config.model {
        if model.starts_with('@') {
            anyhow::bail!(
                "agent '{}': runtime claude-cli does not resolve Rho model aliases; \
set a Claude model name or alias (for example opus), not '{model}'",
                definition.id
            );
        }
    }
    let reasoning =
        rho_other_agents::claude_runtime::fence::require_claude_reasoning(config.reasoning)
            .map_err(|error| anyhow::anyhow!("agent '{}': {error}", definition.id))?;

    // Binder snapshots host permission mode and the shared step budget.
    Ok(BoundRuntime::ClaudeCli {
        model: config.model.clone(),
        tools: config.tools.clone().into_vec(),
        rho_tools,
        inherit_claude_config: config.inherit_claude_config,
        permission_mode: host_config.permission_mode,
        max_turns: crate::sdk_config::run_step_limit()
            .get()
            .try_into()
            .expect("run step limit fits in u64"),
        reasoning,
        options: config.options.clone(),
    })
}
