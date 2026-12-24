use super::CommandId;

/// Current session facts used to advertise built-in commands. These do not
/// authorize execution: a hidden command can still accept useful actions,
/// such as disabling a saved preference on an unsupported model.
pub(crate) struct CommandContext {
    pub fast_mode_supported: bool,
    pub persistent_reasoning_supported: bool,
}

impl CommandContext {
    pub(crate) fn is_discoverable(&self, command: CommandId) -> bool {
        match command {
            CommandId::Fast => self.fast_mode_supported,
            CommandId::Persistent => self.persistent_reasoning_supported,
            CommandId::AddDir
            | CommandId::Advisor
            | CommandId::New
            | CommandId::Login
            | CommandId::Logout
            | CommandId::Model
            | CommandId::RefreshModels
            | CommandId::Remember
            | CommandId::Resume
            | CommandId::Rewind
            | CommandId::Sessions
            | CommandId::Tree
            | CommandId::Config
            | CommandId::ChildSessions
            | CommandId::Context
            | CommandId::Permissions
            | CommandId::Info
            | CommandId::Init
            | CommandId::Help
            | CommandId::Compact
            | CommandId::Handoff
            | CommandId::Copy
            | CommandId::Skills
            | CommandId::Theme
            | CommandId::Hooks
            | CommandId::Agents
            | CommandId::CreateAgent
            | CommandId::Attach
            | CommandId::Background
            | CommandId::Changelog
            | CommandId::Codemode
            | CommandId::Diff
            | CommandId::Doctor
            | CommandId::Jobs
            | CommandId::Limits
            | CommandId::Export
            | CommandId::Mcp
            | CommandId::Title
            | CommandId::Workflow
            | CommandId::Side
            | CommandId::Spend
            | CommandId::Todo
            | CommandId::Exit => true,
        }
    }
}

#[cfg(test)]
#[path = "availability_tests.rs"]
mod tests;
