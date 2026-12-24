//! What the user may change of a catalog agent. One source of truth for the
//! TUI's `/agents` (its sections, Enter verb, and markers) and the daemon's
//! `rho/agents/*`, so both offer and refuse the same changes.

use super::{AgentCatalogEntry, AgentOrigin, AgentRuntimeSpec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentAccess {
    /// One of the user's files: `~/.rho/agents` or a trusted project's
    /// `.agents/agents`.
    Editable,
    /// A reserved internal agent, whose model the user may pick.
    Internal,
    /// A read-only file whose model the user may still pick, stored as an
    /// `[internal_agents.<id>]` override.
    ModelOnly,
    ReadOnly,
}

impl AgentAccess {
    pub(crate) fn of(entry: &AgentCatalogEntry) -> Self {
        match entry.metadata.origin {
            AgentOrigin::RhoHome | AgentOrigin::Project => Self::Editable,
            AgentOrigin::Internal => Self::Internal,
            // Only Rho agents take a model override at bind.
            AgentOrigin::UserPlugin | AgentOrigin::ProjectPlugin => {
                match entry.definition.runtime {
                    AgentRuntimeSpec::Rho { .. } => Self::ModelOnly,
                    AgentRuntimeSpec::ClaudeCli(_)
                    | AgentRuntimeSpec::Antigravity(_)
                    | AgentRuntimeSpec::Devin(_)
                    | AgentRuntimeSpec::Kiro(_) => Self::ReadOnly,
                }
            }
            AgentOrigin::BuiltIn | AgentOrigin::AgentsHome | AgentOrigin::Workflow => {
                Self::ReadOnly
            }
        }
    }
}
