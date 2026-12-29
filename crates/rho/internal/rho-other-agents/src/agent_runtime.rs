use std::{borrow::Cow, fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Which harness executes an agent definition.
///
/// Runtime is independent of model selection. `Rho` uses Rho's own loop and
/// tool vocabulary. `ClaudeCli` delegates the loop to Claude Code over
/// `claude-agent-acp` and uses Claude Code tool names. `Antigravity` delegates
/// the loop to `agy acp` and uses the closed Antigravity tool vocabulary.
/// `Devin` delegates the loop to Devin Cloud over `devin acp --cloud`, whose
/// agent runs every tool on its own VM. `Kiro` delegates the loop to
/// `kiro-cli acp`, whose tools the permission mode decides.
#[derive(
    Clone, Copy, Debug, Default, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum AgentRuntime {
    #[default]
    Rho,
    ClaudeCli,
    Antigravity,
    Devin,
    Kiro,
}

impl AgentRuntime {
    /// Every runtime, rho's first.
    pub const ALL: [Self; 5] = [
        Self::Rho,
        Self::ClaudeCli,
        Self::Antigravity,
        Self::Devin,
        Self::Kiro,
    ];

    /// The built-in agent a daemon session on this runtime runs as, whose
    /// id is the runtime's name: `None` for rho, whose sessions run as any
    /// agent of rho's runtime. Of the agents written for another runtime
    /// only these run a session; a user's runs only through the `agent`
    /// tool. Claude Code also runs agents of rho's (`on_runtime`).
    /// The ids are reserved from every tier, so no file stands in for them.
    pub fn session_agent(self) -> Option<&'static str> {
        match self {
            Self::Rho => None,
            Self::ClaudeCli | Self::Antigravity | Self::Devin | Self::Kiro => Some(self.as_str()),
        }
    }

    /// The provider an agent on this runtime names its models under, in
    /// its run identity and its session's options; `None` for rho, whose
    /// models name their own. Rho's own providers never take these names.
    pub fn model_provider(self) -> Option<&'static str> {
        match self {
            Self::Rho => None,
            Self::ClaudeCli => Some(crate::claude_runtime::models::CLAUDE_CODE_SOURCE_LABEL),
            Self::Antigravity => Some(crate::antigravity_runtime::ANTIGRAVITY_LABEL_NAME),
            Self::Devin => Some(crate::devin_runtime::DEVIN_LABEL_NAME),
            Self::Kiro => Some(crate::kiro_runtime::KIRO_LABEL_NAME),
        }
    }

    /// The runtime that runs models named under `provider`: an agent's
    /// runtime for the provider it names its models under, which no custom
    /// provider may take, else rho's.
    pub fn of_model_provider(provider: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|runtime| runtime.model_provider() == Some(provider))
            .unwrap_or(Self::Rho)
    }

    /// Whether the runtime ships as a preview: offered like any other, but
    /// not yet proven against its live service in this release. Where rho
    /// offers or names the runtime on its own, it says so beside the name
    /// ([`Self::label`], [`Self::display_label`]).
    pub fn is_preview(self) -> bool {
        match self {
            Self::Devin | Self::Kiro => true,
            Self::Rho | Self::ClaudeCli | Self::Antigravity => false,
        }
    }

    /// [`Self::as_str`], marked `(preview)` while the runtime is one: how
    /// rows that name the runtime by its id, such as `/doctor`'s, show it.
    pub fn label(self) -> Cow<'static, str> {
        if self.is_preview() {
            format!("{} (preview)", self.as_str()).into()
        } else {
            self.as_str().into()
        }
    }

    /// [`Self::display_name`], followed by `preview` while the runtime is
    /// one: how a person is shown the runtime, or its own agent, where rho
    /// names it beside what it runs.
    pub fn display_label(self) -> Cow<'static, str> {
        if self.is_preview() {
            format!("{} preview", self.display_name()).into()
        } else {
            self.display_name().into()
        }
    }

    /// The runtime's name for people.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Rho => "Rho",
            Self::ClaudeCli => "Claude Code",
            Self::Antigravity => "Antigravity",
            Self::Devin => "Devin",
            Self::Kiro => "Kiro",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rho => "rho",
            Self::ClaudeCli => "claude-cli",
            Self::Antigravity => "antigravity",
            Self::Devin => "devin",
            Self::Kiro => "kiro",
        }
    }

    /// Whether this runtime delegates the agent loop to an external binary.
    ///
    /// True for every runtime but [`Self::Rho`]. Those runtimes pass `model`
    /// through to the harness and do not use Rho provider or auth.
    pub fn is_external_cli(self) -> bool {
        match self {
            Self::Rho => false,
            Self::ClaudeCli | Self::Antigravity | Self::Devin | Self::Kiro => true,
        }
    }
}

impl fmt::Display for AgentRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for AgentRuntime {
    type Err = AgentRuntimeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "rho" => Ok(Self::Rho),
            "claude-cli" => Ok(Self::ClaudeCli),
            "antigravity" => Ok(Self::Antigravity),
            "devin" => Ok(Self::Devin),
            "kiro" => Ok(Self::Kiro),
            REMOVED_CURSOR_RUNTIME => Err(AgentRuntimeError::Removed {
                value: value.to_string(),
            }),
            _ => Err(AgentRuntimeError::Unknown {
                value: value.to_string(),
            }),
        }
    }
}

/// The `runtime:` value of the Cursor Agent runtime, which rho no longer
/// ships. A definition that still names it gets [`AgentRuntimeError::Removed`]
/// rather than the generic unknown-runtime error.
const REMOVED_CURSOR_RUNTIME: &str = "cursor";

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum AgentRuntimeError {
    // Models read this too, so it leaves out Kiro while that is a preview.
    #[error("unknown runtime '{value}'; expected rho, claude-cli, antigravity, or devin")]
    Unknown { value: String },
    #[error("runtime '{value}' was removed in rho 3.10; use claude-cli or antigravity")]
    Removed { value: String },
}

impl From<AgentRuntime> for rho_protocol::AgentRuntime {
    fn from(runtime: AgentRuntime) -> Self {
        match runtime {
            AgentRuntime::Rho => Self::Rho,
            AgentRuntime::ClaudeCli => Self::ClaudeCli,
            AgentRuntime::Antigravity => Self::Antigravity,
            AgentRuntime::Devin => Self::Devin,
            AgentRuntime::Kiro => Self::Kiro,
        }
    }
}

/// A runtime this daemon knows; a wire value it does not is the error.
impl TryFrom<rho_protocol::AgentRuntime> for AgentRuntime {
    type Error = rho_protocol::AgentRuntime;

    fn try_from(runtime: rho_protocol::AgentRuntime) -> Result<Self, Self::Error> {
        match runtime {
            rho_protocol::AgentRuntime::Rho => Ok(Self::Rho),
            rho_protocol::AgentRuntime::ClaudeCli => Ok(Self::ClaudeCli),
            rho_protocol::AgentRuntime::Antigravity => Ok(Self::Antigravity),
            rho_protocol::AgentRuntime::Devin => Ok(Self::Devin),
            rho_protocol::AgentRuntime::Kiro => Ok(Self::Kiro),
            unknown => Err(unknown),
        }
    }
}

#[cfg(test)]
#[path = "agent_runtime_tests.rs"]
mod tests;
