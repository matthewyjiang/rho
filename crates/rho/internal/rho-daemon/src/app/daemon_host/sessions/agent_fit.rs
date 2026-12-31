//! What a session holds that the runtime of its agent does not take, which
//! is refused rather than left unused: an agent of another runtime keeps its
//! own tools, instructions and conversation. Claude Code takes added
//! directories; the rest only Rho's loop takes. An open on such an agent and
//! a switch to one refuse the same things in the same words.

use std::{fmt, path::PathBuf};

use super::setup::Setup;
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::{app::session_runtime::LeftOut, session::SessionPersistence};

/// What a session holds that not every runtime takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RhoOnly {
    /// Rho's tools, subagents or system prompt the session leaves out,
    /// which a client that leaves them out must not get the agent's
    /// instead.
    pub(super) left_out: LeftOut,
    /// The directories added to it, of which one that is gone counts no
    /// more: a reopen leaves it out.
    pub(super) added_dirs: Vec<PathBuf>,
    /// MCP servers of the session's client.
    pub(super) client_mcp: bool,
    /// A system prompt of the session's client.
    pub(super) client_prompt: bool,
    pub(super) persistence: SessionPersistence,
}

/// The first part of a session [`RhoOnly::refusal`] finds its runtime does
/// not take, which names it for people.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refused {
    LeftOut,
    AddedDirs,
    ClientMcp,
    ClientPrompt,
    Unsaved,
}

impl RhoOnly {
    /// A saved session that holds nothing of the kind.
    #[cfg(test)]
    pub(super) const NOTHING: Self = Self {
        left_out: LeftOut {
            tools: false,
            subagents: false,
            system_prompt: false,
        },
        added_dirs: Vec::new(),
        client_mcp: false,
        client_prompt: false,
        persistence: SessionPersistence::Saved,
    };

    /// What of `setup`, a session's as it opens, not every runtime takes.
    pub(super) fn of(setup: &Setup) -> Self {
        Self {
            left_out: setup.left_out,
            added_dirs: setup.added_dirs.as_slice().to_vec(),
            client_mcp: !setup.host_mcp.is_empty(),
            client_prompt: setup.host_prompt.is_some(),
            persistence: setup.persistence,
        }
    }

    /// Why an agent on `runtime` cannot run the session; `None` when it
    /// takes all the session holds, as Rho's loop does.
    pub(super) fn refusal(&self, runtime: AgentRuntime) -> Option<Refused> {
        let takes_added_dirs = match runtime {
            AgentRuntime::Rho => return None,
            AgentRuntime::ClaudeCli => true,
            AgentRuntime::Antigravity | AgentRuntime::Devin | AgentRuntime::Kiro => false,
        };
        if self.left_out != LeftOut::default() {
            Some(Refused::LeftOut)
        } else if !takes_added_dirs && self.added_dirs.iter().any(|dir| dir.is_dir()) {
            Some(Refused::AddedDirs)
        } else if self.client_mcp {
            Some(Refused::ClientMcp)
        } else if self.client_prompt {
            Some(Refused::ClientPrompt)
        } else {
            match self.persistence {
                SessionPersistence::Ephemeral => Some(Refused::Unsaved),
                SessionPersistence::Saved => None,
            }
        }
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self {
            Self::LeftOut => "leaving out tools, subagents or the system prompt",
            Self::AddedDirs => "added directories",
            Self::ClientMcp => "MCP servers of its client's",
            Self::ClientPrompt => "system prompt of its client's",
            Self::Unsaved => "unsaved session: it keeps its conversation between turns",
        };
        write!(f, "an agent of another runtime takes no {what}")
    }
}

#[cfg(test)]
#[path = "agent_fit_tests.rs"]
mod tests;
