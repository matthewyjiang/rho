//! Bind ACP subagent runtimes (Antigravity, Devin, Kiro).
//!
//! Each runs as a delegated child or a daemon session's root and takes a
//! pass-through model string. Antigravity supports only Plan and Bypass,
//! Devin only Bypass, and Kiro Supervised too where a person attends the
//! run, which no delegated run has. Bind checks so launch never reaches spawn. A
//! daemon session's open checks the mode instead (`acp_turns`), since the
//! session may keep another.

use crate::{
    agent::{AgentDefinition, AntigravityAgentConfig, DevinAgentConfig, KiroAgentConfig, RhoTools},
    config::Config,
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::antigravity_runtime::tools::AntigravityTool;
use rho_other_agents::{
    acp_runtime::person::Attendance, antigravity_runtime::fence::AntigravityFence,
    kiro_runtime::fence::KiroFence, permission::PermissionMode,
};
use rho_workflow::ResolvedAgent;

use super::{AgentInvocation, AgentRole, BoundRuntime};

/// Binds `definition` with `config`, its own or what stands in for it, and
/// `rho_tools`.
pub(super) fn bind_antigravity_runtime(
    definition: &AgentDefinition,
    config: &AntigravityAgentConfig,
    rho_tools: RhoTools,
    invocation: &AgentInvocation,
    host_config: &Config,
) -> anyhow::Result<BoundRuntime> {
    check_delegated_pass_through(
        definition,
        AgentRuntime::Antigravity,
        config.model.as_deref(),
        invocation,
        "gemini-3.8-flash",
    )?;
    match invocation.role {
        // A daemon session's open checks the mode it runs in, which may be
        // one the session keeps rather than this one.
        AgentRole::DaemonRoot => {}
        AgentRole::Delegated
        | AgentRole::Workflow
        | AgentRole::InteractiveRoot
        | AgentRole::AutomationRoot => {
            AntigravityFence::new(host_config.permission_mode, &config.tools)
                .map_err(|error| anyhow::anyhow!("agent '{}': {error}", definition.id))?;
        }
    }
    Ok(BoundRuntime::Antigravity {
        model: config.model.clone(),
        tools: config.tools.clone(),
        rho_tools,
        permission_mode: host_config.permission_mode,
        options: config.options.clone(),
    })
}

pub(super) fn bind_devin_runtime(
    definition: &AgentDefinition,
    config: &DevinAgentConfig,
    invocation: &AgentInvocation,
    host_config: &Config,
) -> anyhow::Result<BoundRuntime> {
    check_delegated_pass_through(
        definition,
        AgentRuntime::Devin,
        config.model.as_deref(),
        invocation,
        "devin-2-5",
    )?;
    match invocation.role {
        // A daemon session's open checks the mode it runs in, which may be
        // one the session keeps rather than this one.
        AgentRole::DaemonRoot => {}
        AgentRole::Delegated
        | AgentRole::Workflow
        | AgentRole::InteractiveRoot
        | AgentRole::AutomationRoot => {
            rho_other_agents::devin_runtime::fence::admit(host_config.permission_mode)
                .map_err(|error| anyhow::anyhow!("agent '{}': {error}", definition.id))?;
        }
    }
    Ok(BoundRuntime::Devin {
        model: config.model.clone(),
        permission_mode: host_config.permission_mode,
        options: config.options.clone(),
    })
}

pub(super) fn bind_kiro_runtime(
    definition: &AgentDefinition,
    config: &KiroAgentConfig,
    invocation: &AgentInvocation,
    host_config: &Config,
) -> anyhow::Result<BoundRuntime> {
    check_delegated_pass_through(
        definition,
        AgentRuntime::Kiro,
        config.model.as_deref(),
        invocation,
        "claude-opus-5.6",
    )?;
    match invocation.role {
        // A daemon session's open checks the mode it runs in, which may be
        // one the session keeps rather than this one, and whether a person
        // attends it.
        AgentRole::DaemonRoot => {}
        AgentRole::Delegated
        | AgentRole::Workflow
        | AgentRole::InteractiveRoot
        | AgentRole::AutomationRoot => {
            KiroFence::new(host_config.permission_mode, Attendance::Unattended)
                .map_err(|error| anyhow::anyhow!("agent '{}': {error}", definition.id))?;
        }
    }
    Ok(BoundRuntime::Kiro {
        model: config.model.clone(),
        permission_mode: host_config.permission_mode,
        options: config.options.clone(),
    })
}

/// A delegated or daemon session role, and no Rho `@alias` model. Parse already rejects
/// aliases; constructed configs (tests, future loaders) must not slip past.
fn check_delegated_pass_through(
    definition: &AgentDefinition,
    runtime: AgentRuntime,
    model: Option<&str>,
    invocation: &AgentInvocation,
    model_example: &str,
) -> anyhow::Result<()> {
    match invocation.role {
        AgentRole::Delegated | AgentRole::Workflow | AgentRole::DaemonRoot => {}
        AgentRole::InteractiveRoot | AgentRole::AutomationRoot => {
            anyhow::bail!(
                "agent '{}': runtime {runtime} runs through the agent tool or as a daemon session, not as an interactive or automation root",
                definition.id
            );
        }
    }
    if let Some(model) = model.filter(|model| model.starts_with('@')) {
        anyhow::bail!(
            "agent '{}': runtime {runtime} does not resolve Rho model aliases; \
set a {runtime} model name (for example {model_example}), not '{model}'",
            definition.id
        );
    }
    Ok(())
}

pub(super) fn frozen_antigravity_runtime(
    frozen: &ResolvedAgent,
    permission_mode: PermissionMode,
) -> anyhow::Result<BoundRuntime> {
    // Plans frozen for agy_acp_server recorded its own arguments and froze
    // its executable, which `agy acp` argv cannot drive.
    if frozen.arguments != rho_other_agents::antigravity_runtime::executable::SERVER_ARGS {
        anyhow::bail!(
            "frozen agent '{}' was planned for the retired agy_acp_server runtime; plan the workflow again",
            frozen.agent_id
        );
    }
    let tools = frozen_tools::<AntigravityTool>(frozen)?;
    AntigravityFence::new(permission_mode, &tools)
        .map_err(|error| anyhow::anyhow!("agent '{}': {error}", frozen.agent_id))?;
    Ok(BoundRuntime::Antigravity {
        model: frozen.model.clone(),
        tools,
        rho_tools: RhoTools::Every,
        permission_mode,
        options: frozen.options.clone().into(),
    })
}

pub(super) fn frozen_devin_runtime(
    frozen: &ResolvedAgent,
    permission_mode: PermissionMode,
) -> anyhow::Result<BoundRuntime> {
    if frozen.arguments != rho_other_agents::devin_runtime::executable::SERVER_ARGS {
        anyhow::bail!(
            "frozen agent '{}' was planned for another Devin command line; plan the workflow again",
            frozen.agent_id
        );
    }
    rho_other_agents::devin_runtime::fence::admit(permission_mode)
        .map_err(|error| anyhow::anyhow!("agent '{}': {error}", frozen.agent_id))?;
    Ok(BoundRuntime::Devin {
        model: frozen.model.clone(),
        permission_mode,
        options: frozen.options.clone().into(),
    })
}

pub(super) fn frozen_kiro_runtime(
    frozen: &ResolvedAgent,
    permission_mode: PermissionMode,
) -> anyhow::Result<BoundRuntime> {
    if frozen.arguments != rho_other_agents::kiro_runtime::executable::SERVER_ARGS {
        anyhow::bail!(
            "frozen agent '{}' was planned for another Kiro command line; plan the workflow again",
            frozen.agent_id
        );
    }
    KiroFence::new(permission_mode, Attendance::Unattended)
        .map_err(|error| anyhow::anyhow!("agent '{}': {error}", frozen.agent_id))?;
    Ok(BoundRuntime::Kiro {
        model: frozen.model.clone(),
        permission_mode,
        options: frozen.options.clone().into(),
    })
}

/// A frozen plan's capability names in a closed tool vocabulary.
fn frozen_tools<T>(frozen: &ResolvedAgent) -> anyhow::Result<Vec<T>>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    frozen
        .capabilities
        .iter()
        .map(|name| {
            name.parse::<T>()
                .map_err(|error| anyhow::anyhow!("frozen agent '{}': {error}", frozen.agent_id))
        })
        .collect()
}
