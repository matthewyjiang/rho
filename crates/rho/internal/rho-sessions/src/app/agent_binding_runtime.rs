//! What binding an agent yields for the runtime it runs on.

use crate::{
    agent::{AgentCapabilities, ReasoningLevel, RhoTools},
    config::Config,
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::antigravity_runtime::tools::AntigravityTool;
use rho_other_agents::{permission::PermissionMode, runtime_options::RuntimeOptions};

/// Capacity class for nested concurrency pools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapacityClass {
    Rho,
    Claude,
    Antigravity,
    Devin,
    Kiro,
}

/// Runtime-specific values produced by binding.
///
/// Callers must match exhaustively so Rho-shaped config and Claude spawn data
/// stay separate after bind.
#[derive(Clone, Debug)]
pub enum BoundRuntime {
    Rho {
        config: Box<Config>,
        capabilities: AgentCapabilities,
    },
    ClaudeCli {
        /// Claude model, byte-for-byte from the definition when set. `None`
        /// means inherit Claude's own default.
        model: Option<String>,
        tools: Vec<String>,
        /// The tools it gets besides those: rho's, where a session serves
        /// them, and Claude's own subagents.
        rho_tools: RhoTools,
        inherit_claude_config: bool,
        /// Snapshot of the parent permission mode at bind time. Claude spawn
        /// maps this; it is not a Rho model/provider config.
        permission_mode: PermissionMode,
        /// Exact Claude `maxTurns` value from the configured step budget.
        max_turns: u64,
        /// Definition `reasoning:`. `None` inherits Claude's default effort.
        reasoning: Option<ReasoningLevel>,
        /// Select config options the agent opens its sessions with
        /// ([`rho_other_agents::runtime_options`]).
        options: RuntimeOptions,
    },
    Antigravity {
        /// Session `model` config option. `None` keeps the server default.
        model: Option<String>,
        tools: Vec<AntigravityTool>,
        /// The tools of rho's it gets besides those, where a session serves
        /// them.
        rho_tools: RhoTools,
        /// Snapshot of the parent permission mode at bind time; Auto / Allow
        /// edits / Supervised already failed at bind.
        permission_mode: PermissionMode,
        /// Select config options the agent opens its sessions with.
        options: RuntimeOptions,
    },
    Devin {
        /// Session `devin_version` config option. `None` keeps Devin's
        /// default.
        model: Option<String>,
        /// Snapshot of the parent permission mode at bind time; every mode
        /// but Bypass already failed at bind.
        permission_mode: PermissionMode,
        /// Select config options the agent opens its sessions with.
        options: RuntimeOptions,
    },
    Kiro {
        /// Session `model` config option. `None` keeps Kiro's default.
        model: Option<String>,
        /// Snapshot of the parent permission mode at bind time; a mode the
        /// run cannot be fenced in already failed at bind.
        permission_mode: PermissionMode,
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
            Self::Kiro { .. } => CapacityClass::Kiro,
        }
    }

    /// The runtime this was bound for.
    pub(in crate::app) fn runtime(&self) -> AgentRuntime {
        match self {
            Self::Rho { .. } => AgentRuntime::Rho,
            Self::ClaudeCli { .. } => AgentRuntime::ClaudeCli,
            Self::Antigravity { .. } => AgentRuntime::Antigravity,
            Self::Devin { .. } => AgentRuntime::Devin,
            Self::Kiro { .. } => AgentRuntime::Kiro,
        }
    }
}
