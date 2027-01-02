//! The single policy boundary for how each command reaches the daemon-owned
//! session. Keep this match exhaustive: every new builtin needs an
//! intentional classification.

use rho_sessions::app::session_workflows as discover;
use rho_sessions::commands::{CommandId, CommandInvocation, CommandParseError};

use super::App;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CommandRoute {
    Ui,
    Options,
    Prompt,
}

pub(super) fn command_route(command: CommandId) -> CommandRoute {
    match command {
        // Session state the daemon owns, changed through the session's
        // options, and settings it saves through `rho/config/set`.
        CommandId::Model
        | CommandId::Permissions
        | CommandId::Fast
        | CommandId::Persistent
        | CommandId::Advisor
        | CommandId::Codemode => CommandRoute::Options,
        // These commands are implemented by the daemon's prompt pipeline.
        CommandId::Init
        | CommandId::Compact
        | CommandId::Handoff
        | CommandId::CreateAgent => CommandRoute::Prompt,
        CommandId::Exit
        | CommandId::Theme
        | CommandId::Help
        | CommandId::Copy
        | CommandId::Changelog
        | CommandId::Diff
        | CommandId::Spend
        | CommandId::Todo
        | CommandId::Config
        | CommandId::ChildSessions
        | CommandId::Skills
        | CommandId::Extensions
        | CommandId::Mcp
        // Quota is a daemon read on the frontend link, not a session prompt.
        | CommandId::Limits
        // Asked of the daemon beside the session, as `/config`'s settings.
        | CommandId::Machines
        // Read from this process's disk and config, which the daemon
        // shares, written through the session (`/title`, `/remember`), or
        // run beside it on a copy of its transcript (`/side`).
        | CommandId::Info
        | CommandId::Doctor
        | CommandId::Jobs
        | CommandId::Triggers
        | CommandId::PullRequest
        | CommandId::Export
        | CommandId::Title
        | CommandId::Remember
        | CommandId::Side
        // Reads run artifacts the daemon writes to the shared rho home.
        | CommandId::Attach
        // What the daemon says the session runs in the background.
        | CommandId::Background
        // Agent definitions are files; the daemon is told when they change.
        | CommandId::Agents
        // Asked of the daemon's session: its reports, the directories its
        // tools reach, and the model lists its options are built from.
        | CommandId::Context
        | CommandId::Hooks
        | CommandId::AddDir
        | CommandId::RemoveDir
        | CommandId::RefreshModels
        // The pickers and prompts are this screen's; the daemon checks and
        // saves the credential, runs the login, and signs out.
        | CommandId::Login
        | CommandId::Logout
        // The daemon opens the session these follow next.
        | CommandId::New
        | CommandId::Resume
        | CommandId::Sessions
        // The hub lists the workspace's workflow store, which the daemon
        // shares; a launch is a prompt the daemon runs.
        | CommandId::Workflow
        // Read from the session's file, which the daemon shares; the
        // daemon moves the session to the node chosen.
        | CommandId::Tree
        // Checkpoints are read from the session's folder too; the daemon
        // restores the files and the conversation.
        | CommandId::Rewind => CommandRoute::Ui,
    }
}

/// What a message's leading `/word` is, when it names no built-in command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SlashWord {
    /// A command the session lists, a saved plan's or run's, which it leaves
    /// out, or `/$<skill>`. Its daemon runs them.
    Command,
    /// `/skill:<name>`, for a skill the session may load.
    Skill(String),
    /// Prose or a path: the message goes to the model as typed.
    Message,
    /// The session's commands are read again first, and the submit with
    /// them.
    Unsettled,
    /// Meant as a command there is none of, and why.
    Refused(String),
}

/// What text sent while a turn runs is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SentText {
    BuiltIn(CommandInvocation),
    /// The other command of this name, which only the daemon runs, to begin
    /// a turn.
    Listed(String),
    /// See [`SlashWord`] for these.
    Unsettled,
    Refused(String),
    Message,
}

/// Whether `name` can only be a command's: `<namespace>:<name>`, as a
/// prompt template, workflow, agent or MCP prompt is named.
fn is_namespaced(name: &str) -> bool {
    name.contains(':') && !name.contains('/') && name.split(':').all(|part| !part.is_empty())
}

/// Whether one slip of the keys turns `name` into `command`: a letter
/// missed, added, or wrong, or two swapped.
fn is_one_slip_from(name: &str, command: &str) -> bool {
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let command: Vec<char> = command.to_lowercase().chars().collect();
    let same_start = name
        .iter()
        .zip(&command)
        .take_while(|(a, b)| a == b)
        .count();
    let (name, command) = (&name[same_start..], &command[same_start..]);
    match (name, command) {
        ([], []) => false,
        ([a, b, name @ ..], [c, d, command @ ..]) if (a, b) == (d, c) && name == command => true,
        ([_, name @ ..], [_, command @ ..]) if name == command => true,
        ([_, rest @ ..], _) if rest == command => true,
        (_, [_, rest @ ..]) => rest == name,
        _ => false,
    }
}

impl App {
    /// The built-in command `text` is, if any. A name whose built-in the
    /// session's runtime cannot run, such as `/compact` or `/context` in a
    /// Claude Code session, is the agent's where the session lists it, which
    /// knows it only in the case it lists.
    pub(super) fn parse_command(
        &self,
        text: &str,
    ) -> Result<Option<CommandInvocation>, CommandParseError> {
        let parsed = rho_sessions::commands::parse_command(text)?;
        match parsed {
            Some(invocation)
                if text[1..].starts_with(&invocation.name)
                    && self.is_the_agents(invocation.id, &invocation.name) =>
            {
                Err(CommandParseError::Unknown(invocation.name))
            }
            parsed => Ok(parsed),
        }
    }

    /// Whether the session's agent answers `/name`, the name of the built-in
    /// `id`, in its place.
    pub(super) fn is_the_agents(&self, id: CommandId, name: &str) -> bool {
        self.command_context().refusal(id).is_some() && self.daemon_prompt_command_available(name)
    }

    /// Settles what the unknown command `/name` a message starts with is.
    /// A daemon sends one it does not know to the model, so only what is
    /// plainly meant as a command is refused.
    pub(super) fn slash_word(&mut self, name: &str) -> SlashWord {
        if self.daemon_prompt_command_available(name) || discover::names_saved_workflow(name) {
            return SlashWord::Command;
        }
        // The protocol's own form of `/skill:<name>`, sent as typed. Any
        // other is prose, as `/$HOME` is.
        if let Some(skill) = name.strip_prefix('$') {
            if self.listed_skills().any(|listed| listed == skill) {
                return SlashWord::Command;
            }
        }
        if let Some(skill) = name.strip_prefix("skill:") {
            if self.daemon_may_load_skill(skill) {
                return SlashWord::Skill(skill.to_owned());
            }
        }
        // No command is named like a path, so there is none to look for.
        if name.contains('/') && !name.contains(':') {
            return SlashWord::Message;
        }
        // The files may hold it since the list was read.
        if self.wait_for_command(name) {
            return SlashWord::Unsettled;
        }
        if let Some(removed) = rho_sessions::commands::removed_command_notice(name) {
            return SlashWord::Refused(removed.to_owned());
        }
        if let Some(command) = self.command_one_slip_from(name) {
            return SlashWord::Refused(format!(
                "unknown command '/{name}'; did you mean /{command}?"
            ));
        }
        if is_namespaced(name) {
            return SlashWord::Refused(format!("unknown command '/{name}'"));
        }
        SlashWord::Message
    }

    /// What the text in the composer is, sent while a turn runs.
    pub(super) fn sent_text(&mut self) -> SentText {
        if self.input_ui.shell_mode().is_some() {
            return SentText::Message;
        }
        let name = match self.parse_input_command() {
            Ok(Some(invocation)) => return SentText::BuiltIn(invocation),
            Ok(None) => return SentText::Message,
            Err(CommandParseError::Unknown(name)) => name,
        };
        match self.slash_word(&name) {
            SlashWord::Command | SlashWord::Skill(_) => {
                let listed = self.listed_command(&name).map(str::to_owned);
                SentText::Listed(listed.unwrap_or(name))
            }
            SlashWord::Message => SentText::Message,
            SlashWord::Unsettled => SentText::Unsettled,
            SlashWord::Refused(notice) => SentText::Refused(notice),
        }
    }

    /// The command `name` is a mistyping of, if any.
    fn command_one_slip_from(&self, name: &str) -> Option<String> {
        let listed = self
            .daemon_options
            .iter()
            .flat_map(|options| &options.commands)
            .filter(|command| command.kind == rho_protocol::CommandKind::Slash)
            .map(|command| command.name.as_str());
        rho_sessions::commands::COMMANDS
            .iter()
            .map(|command| command.name)
            .chain(listed)
            .find(|command| is_one_slip_from(name, command))
            .map(str::to_owned)
    }

    /// Says why the message in the composer was not sent; it stays there.
    /// The status said that its command was looked for, so it changes too.
    pub(super) fn refuse_slash_word(&mut self, notice: String) {
        self.set_status(&notice);
        self.say_refused(notice);
    }

    /// Says that the daemon's session does not offer the built-in prompt
    /// command `/name`.
    pub(super) fn daemon_command_unavailable(&mut self, name: &str) {
        self.say_refused(format!("/{name} is not available in a daemon session yet"));
    }

    /// Whether the daemon's session offers the built-in prompt command `id`
    /// under any of its names: `/agents create` runs as the `/create-agent`
    /// it lists.
    pub(super) fn daemon_offers_built_in(&self, id: CommandId) -> bool {
        rho_sessions::commands::COMMANDS
            .iter()
            .filter(|spec| spec.id == id)
            .any(|spec| self.daemon_prompt_command_available(spec.name))
    }

    /// Whether the daemon's session lists the skill `name`, or lists no
    /// skill at all: a session with the skill tool lists the built-in ones,
    /// so that one has no skill tool, and the daemon says so.
    pub(super) fn daemon_may_load_skill(&self, name: &str) -> bool {
        let mut skills = self.listed_skills().peekable();
        skills.peek().is_none() || skills.any(|skill| skill == name)
    }

    /// The names of the skills the daemon's session lists.
    fn listed_skills(&self) -> impl Iterator<Item = &str> {
        self.daemon_options
            .iter()
            .flat_map(|options| &options.commands)
            .filter(|command| command.kind == rho_protocol::CommandKind::Skill)
            .map(|command| command.name.as_str())
    }

    /// Dynamic commands must be sent verbatim, not expanded with the local
    /// workflow, MCP, template or skill runtime.
    pub(super) fn daemon_prompt_command_available(&self, name: &str) -> bool {
        self.listed_command(name).is_some()
    }

    /// The name the daemon's session lists the command `name` under.
    fn listed_command(&self, name: &str) -> Option<&str> {
        self.daemon_options
            .iter()
            .flat_map(|options| &options.commands)
            .filter(|command| command.kind == rho_protocol::CommandKind::Slash)
            .map(|command| command.name.as_str())
            .find(|listed| listed.eq_ignore_ascii_case(name))
    }
}

#[cfg(test)]
#[path = "daemon_gate_tests.rs"]
mod tests;
