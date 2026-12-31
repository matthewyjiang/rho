//! Bind the Claude Code runtime (`runtime: claude-cli`).
//!
//! It runs as a delegated child, a workflow node or a daemon session's
//! root, takes a pass-through model and reasoning, and snapshots the host's
//! permission mode and the shared step budget.

use std::sync::{Arc, RwLock};

use rho_other_agents::claude_runtime::models::DEFAULT_MODEL;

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

/// What a Claude Code session runs on now, shared with the runs it starts:
/// the model its adapter says, where it says one, else the one it was set to.
///
/// A session set to no model runs on the one the settings files it loads
/// name, and a run it starts may load others. The effort is only ever the one
/// set: claude-agent-acp 0.114.0 reports the settings files' effort for a
/// session that loads none of them.
#[derive(Clone, Debug, Default)]
pub struct RunningClaudeModel(Arc<RwLock<Running>>);

#[derive(Debug, Default)]
struct Running {
    set: ClaudeModel,
    reported: Option<String>,
}

impl RunningClaudeModel {
    /// A turn starts with the session set to `model`.
    pub fn starts_on(&self, model: ClaudeModel) {
        *self.0.write().expect("running model lock") = Running {
            set: model,
            reported: None,
        };
    }

    /// The turn's adapter says the session runs on `model`.
    pub fn reported(&self, model: &str) {
        self.0.write().expect("running model lock").reported = Some(model.to_owned());
    }

    pub(in crate::app) fn now(&self) -> ClaudeModel {
        let running = self.0.read().expect("running model lock");
        let Running { set, reported } = &*running;
        let model = match (&set.model, reported.as_deref()) {
            // The adapter's word for a model it doesn't list, too.
            (Some(set), None | Some(DEFAULT_MODEL)) => Some(set.clone()),
            (_, reported) => reported.map(str::to_owned),
        };
        ClaudeModel {
            model,
            effort: set.effort,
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
