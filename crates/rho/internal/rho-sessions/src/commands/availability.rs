use std::sync::Arc;

use rho_protocol::{AgentRuntime, SessionCapability, SessionCapabilityStatus};

use super::CommandId;

/// What runs a session's turns, and what that keeps the session from doing,
/// as the daemon last said (`SessionEvent::Engine`). The default is Rho's
/// own loop, which can do everything: a session not opened yet, or one of a
/// daemon that says nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionEngine {
    pub runtime: AgentRuntime,
    pub(crate) capabilities: Vec<SessionCapabilityStatus>,
}

impl Default for SessionEngine {
    fn default() -> Self {
        Self {
            runtime: AgentRuntime::Rho,
            capabilities: Vec::new(),
        }
    }
}

impl SessionEngine {
    pub fn new(runtime: AgentRuntime, capabilities: Vec<SessionCapabilityStatus>) -> Self {
        Self {
            runtime,
            capabilities,
        }
    }

    /// Whether Rho's own loop runs the session, not another runtime's agent.
    pub fn is_rho(&self) -> bool {
        self.runtime == AgentRuntime::Rho
    }

    /// Why the session cannot do `capability`, in the daemon's words for a
    /// person; `None` when it can.
    pub fn unavailable(&self, capability: SessionCapability) -> Option<&str> {
        self.capabilities
            .iter()
            .find(|status| status.capability == capability)?
            .unavailable
            .as_deref()
    }
}

/// Current session facts used to advertise built-in commands, and to refuse
/// those its runtime cannot run. A command hidden for its model's sake can
/// still accept useful actions, such as disabling a saved preference on an
/// unsupported model.
pub struct CommandContext {
    pub fast_mode_supported: bool,
    pub persistent_reasoning_supported: bool,
    pub engine: Arc<SessionEngine>,
}

impl CommandContext {
    pub fn is_discoverable(&self, command: CommandId) -> bool {
        self.refusal(command).is_none()
            && match Need::of(command) {
                Need::FastMode => self.fast_mode_supported,
                Need::PersistentReasoning => self.persistent_reasoning_supported,
                Need::Nothing | Need::Session(_) => true,
            }
    }

    /// Why the session's runtime cannot run `command`, in the daemon's
    /// words; `None` when it can.
    pub fn refusal(&self, command: CommandId) -> Option<&str> {
        let capability = match Need::of(command) {
            Need::Nothing => return None,
            Need::FastMode | Need::PersistentReasoning => SessionCapability::ModelSettings,
            Need::Session(capability) => capability,
        };
        self.engine.unavailable(capability)
    }
}

/// What a command needs to do anything in a session.
enum Need {
    Nothing,
    /// A session that can do this.
    Session(SessionCapability),
    /// A model with fast mode, in a session that sets its model's settings.
    FastMode,
    /// A model with persistent reasoning, in such a session.
    PersistentReasoning,
}

impl Need {
    fn of(command: CommandId) -> Self {
        match command {
            CommandId::Fast => Self::FastMode,
            CommandId::Persistent => Self::PersistentReasoning,
            CommandId::AddDir | CommandId::RemoveDir => {
                Self::Session(SessionCapability::AddDirectory)
            }
            // A handoff starts over from a summary Rho's compaction writes.
            CommandId::Compact | CommandId::Handoff => Self::Session(SessionCapability::Compact),
            CommandId::ChildSessions => Self::Session(SessionCapability::Delegation),
            CommandId::Context => Self::Session(SessionCapability::ContextReports),
            CommandId::Hooks => Self::Session(SessionCapability::Hooks),
            // A session that cannot reload Rho's MCP servers has none to list.
            CommandId::Mcp => Self::Session(SessionCapability::McpReload),
            CommandId::Model => Self::Session(SessionCapability::SwitchModel),
            CommandId::Permissions => Self::Session(SessionCapability::PermissionMode),
            CommandId::Rewind | CommandId::Tree => Self::Session(SessionCapability::Rewind),
            CommandId::Side => Self::Session(SessionCapability::SideChat),
            // `/remember` still writes the file later sessions read.
            CommandId::Remember
            | CommandId::Advisor
            | CommandId::New
            | CommandId::Login
            | CommandId::Logout
            | CommandId::RefreshModels
            | CommandId::Resume
            | CommandId::Sessions
            | CommandId::Config
            | CommandId::Info
            | CommandId::Init
            | CommandId::Help
            | CommandId::Copy
            | CommandId::Skills
            | CommandId::Theme
            | CommandId::Agents
            | CommandId::CreateAgent
            | CommandId::Attach
            | CommandId::Background
            | CommandId::Changelog
            | CommandId::Codemode
            | CommandId::Diff
            | CommandId::Doctor
            | CommandId::Jobs
            | CommandId::Triggers
            | CommandId::PullRequest
            | CommandId::Limits
            | CommandId::Machines
            | CommandId::Export
            | CommandId::Extensions
            | CommandId::Title
            | CommandId::Workflow
            | CommandId::Spend
            | CommandId::Todo
            | CommandId::Exit => Self::Nothing,
        }
    }
}

#[cfg(test)]
#[path = "availability_tests.rs"]
mod tests;
