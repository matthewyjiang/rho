//! What Rho's loop alone takes, which a session an agent of another runtime
//! runs is refused rather than left unused: its agent keeps its own tools,
//! instructions and conversation. An open on such an agent and a switch to
//! one refuse the same things in the same words.

use std::fmt;

use super::setup::Setup;
use crate::{app::session_runtime::LeftOut, session::SessionPersistence};

/// What a session holds that only Rho's loop takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RhoOnly {
    /// Rho's tools, subagents or system prompt the session leaves out,
    /// which a client that leaves them out must not get the agent's
    /// instead.
    pub(super) left_out: LeftOut,
    pub(super) added_dirs: bool,
    /// MCP servers of the session's client.
    pub(super) client_mcp: bool,
    /// A system prompt of the session's client.
    pub(super) client_prompt: bool,
    pub(super) persistence: SessionPersistence,
}

/// The first part of a session [`RhoOnly::refusal`] finds only Rho's loop
/// takes, which names it for people.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refused {
    LeftOut,
    AddedDirs,
    ClientMcp,
    ClientPrompt,
    Unsaved,
}

impl RhoOnly {
    /// What of `setup`, a session's as it opens, only Rho's loop takes.
    pub(super) fn of(setup: &Setup) -> Self {
        Self {
            left_out: setup.left_out,
            added_dirs: !setup.added_dirs.as_slice().is_empty(),
            client_mcp: !setup.host_mcp.is_empty(),
            client_prompt: setup.host_prompt.is_some(),
            persistence: setup.persistence,
        }
    }

    /// Why an agent of another runtime cannot run the session; `None`
    /// when it holds nothing only Rho's loop takes.
    pub(super) fn refusal(&self) -> Option<Refused> {
        if self.left_out != LeftOut::default() {
            Some(Refused::LeftOut)
        } else if self.added_dirs {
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
