//! The slash commands the session's agent names over ACP, which the session
//! lists for its clients. An agent names them only as a run starts its
//! process, so the session's folder keeps the last list for the clients and
//! turns that come before the next run; a session no run has named any for
//! lists none.

use std::path::{Path, PathBuf};

use rho_protocol::SessionCommand;

use rho_other_agents::cli_runtime::{CliPrompt, PromptBlock, PromptKind};

/// Where in the session's folder the list is kept.
const COMMANDS_FILE: &str = "commands.json";

/// The commands that change what the session's own settings show, its model,
/// effort, fast mode and output style, behind rho's back.
const SETTINGS: [&str; 6] = [
    "autocompact",
    "config",
    "effort",
    "fast",
    "model",
    "output-style",
];

/// Starts the names of an agent's internal commands.
const INTERNAL: &str = "__";

/// The commands the session's agent last named.
pub(super) struct AgentCommands {
    path: PathBuf,
    named: Vec<SessionCommand>,
}

impl AgentCommands {
    /// Those kept in the session's folder `artifacts`.
    pub(super) fn in_folder(artifacts: &Path) -> Self {
        let path = artifacts.join(COMMANDS_FILE);
        let named = match std::fs::read(&path) {
            Ok(kept) => serde_json::from_slice(&kept).unwrap_or_else(|error| {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns::commands", path = %path.display(), %error, "could not read the agent's commands");
                Vec::new()
            }),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns::commands", path = %path.display(), %error, "could not read the agent's commands");
                }
                Vec::new()
            }
        };
        Self { path, named }
    }

    /// The agent named `commands`, in place of those before.
    pub(super) fn replace(&mut self, commands: Vec<SessionCommand>) {
        if self.named == commands {
            return;
        }
        self.named = commands;
        let written = serde_json::to_vec(&self.named)
            .map_err(std::io::Error::other)
            .and_then(|bytes| rho_atomic_file::write_bytes_atomically(&self.path, &bytes));
        if let Err(error) = written {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns::commands", path = %self.path.display(), %error, "could not keep the agent's commands");
        }
    }

    /// Those the session lists: all but the ones that go against rho's own
    /// settings, and the agent's internal ones. The agent still runs one
    /// left out when a person types it.
    pub(super) fn listed(&self) -> Vec<SessionCommand> {
        self.named
            .iter()
            .filter(|command| {
                !SETTINGS.contains(&command.name.as_str()) && !command.name.starts_with(INTERNAL)
            })
            .cloned()
            .collect()
    }

    /// How the agent reads `prompt`: as a command when its last text block
    /// starts with the name of one, listed or not.
    pub(super) fn kind_of(&self, prompt: &CliPrompt) -> PromptKind {
        let text = prompt.blocks().iter().rev().find_map(|block| match block {
            PromptBlock::Text { text } => Some(text.as_str()),
            PromptBlock::Image { .. } => None,
        });
        let name = text
            .and_then(|text| text.strip_prefix('/'))
            .and_then(|rest| rest.split(char::is_whitespace).next());
        match name {
            Some(name) if self.named.iter().any(|command| command.name == name) => {
                PromptKind::Command
            }
            _ => PromptKind::Message,
        }
    }
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
