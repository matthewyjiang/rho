//! What a session on another runtime runs an agent of rho's with as its
//! subagent: whether the runtime can hold it to the session's permission
//! mode, what it goes without there, and how a refusal reads.

use rho_other_agents::{
    acp_runtime::person::Attendance,
    agent_runtime::AgentRuntime,
    antigravity_runtime::{
        fence::{AntigravityFence, AntigravityFenceError},
        tools::AntigravityTool,
    },
    claude_runtime::fence::{ClaudeFence, ClaudeFenceError},
    permission::PermissionMode,
};
use thiserror::Error;

use crate::agent::{AgentId, AgentRuntimeSpec, CannotRun, StandIn, ToolCapability};

use super::BoundAgent;

/// An agent bound for a delegated run.
pub(in crate::app) struct BoundChild {
    pub(in crate::app) bound: BoundAgent,
    /// What its definition names that the run has nothing for on the
    /// session's runtime.
    pub(in crate::app) goes_without: Vec<String>,
}

/// Why a session's runtime can't run an agent as its subagent, and what to
/// do.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error(
    "`{agent}` can't run on {}{why}; name a `model` to run it on Rho",
    runtime.display_name()
)]
pub(super) struct ChildRefused {
    pub(super) agent: AgentId,
    pub(super) runtime: AgentRuntime,
    pub(super) why: WhyRefused,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub(super) enum WhyRefused {
    #[error(": {0}")]
    Agent(CannotRun),
    #[error(" in {}: {}", .0.label(), .1)]
    Mode(PermissionMode, Unheld),
}

/// Why a runtime can't hold an agent to a permission mode.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub(super) enum Unheld {
    #[error("its tools include some that mode would have to ask about")]
    Asks,
    #[error("nobody can answer its approvals")]
    Unattended,
    #[error("that runtime has none of the tools it lists")]
    NoTools,
    #[error("it lists no tool that reads a file there")]
    NoReads,
    #[error("that runtime has no such mode")]
    NoMode,
}

/// Whether `stand_in`'s runtime can hold it to `mode`, with someone to ask
/// as `attendance` says.
pub(super) fn hold(
    stand_in: &StandIn,
    mode: PermissionMode,
    attendance: Attendance,
) -> Result<(), Unheld> {
    match &stand_in.runtime {
        AgentRuntimeSpec::ClaudeCli(config) => ClaudeFence::new(
            mode,
            config.tools.as_slice(),
            config.inherit_claude_config,
            attendance,
        )
        .map(drop)
        .map_err(|error| match error {
            ClaudeFenceError::Unbound => Unheld::Asks,
            ClaudeFenceError::SupervisedUnsupported => Unheld::Unattended,
        }),
        AgentRuntimeSpec::Antigravity(config) => AntigravityFence::new(mode, &config.tools)
            .map(drop)
            .map_err(|error| match error {
                AntigravityFenceError::ApprovalUnsupported(_) => Unheld::NoMode,
                AntigravityFenceError::NoToolsAllowed => Unheld::NoTools,
                AntigravityFenceError::NoReadOnlyToolsInPlan => Unheld::NoReads,
            }),
        AgentRuntimeSpec::Rho { .. } | AgentRuntimeSpec::Devin(_) | AgentRuntimeSpec::Kiro(_) => {
            Ok(())
        }
    }
}

/// What `stand_in`'s definition names that its run in `mode` has nothing
/// for, though one on rho's loop would. Every other listed tool has a
/// counterpart there or is served.
pub(super) fn goes_without(stand_in: &StandIn, mode: PermissionMode) -> Vec<String> {
    let mut without = Vec::new();
    // agy's fence keeps only the tools that read files in Plan, where rho's
    // loop searches the web too.
    if let (AgentRuntimeSpec::Antigravity(config), PermissionMode::Plan) = (&stand_in.runtime, mode)
    {
        if config.tools.contains(&AntigravityTool::SearchWeb) {
            without.push(format!("`{}`", ToolCapability::WebSearch));
        }
    }
    if let Some(level) = stand_in.lost_reasoning {
        without.push(format!("reasoning level `{level}`"));
    }
    without
}
