//! Whose loop calls a tool set's tools, how results reach it, and what a
//! host that serves the tools to an agent on another runtime reads of them.

use std::sync::Arc;

use rho_sdk::tool::Tool;

use crate::{
    agent::{is_file_or_shell, AgentCapabilities, ToolCapability},
    app::session_events::SentPlan,
    config::{CodemodeMode, Config},
};

/// Whose loop calls a tool set's tools, which decides how they are declared
/// and which only rho's own loop can use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolCaller {
    /// Rho's own loop: it gets recall of the tool results its compaction
    /// elided.
    #[default]
    RhoLoop,
    /// An agent on another runtime that rho serves the tools to over MCP:
    /// it compacts on its own, so it gets no recall, and the tools it gets
    /// beside `codemode` stay declared whatever the config's mode, which
    /// is about rho's own loop. The results of the background work its
    /// tools start reach it as [`IdleDelivery::clause`] says.
    ExternalAgent(IdleDelivery),
}

impl ToolCaller {
    /// How `codemode` presents the other tools to it under `config`.
    pub(super) fn codemode_mode(self, config: &Config) -> CodemodeMode {
        match self {
            Self::RhoLoop => config.codemode.mode,
            Self::ExternalAgent(_) => CodemodeMode::On,
        }
    }
}

impl super::ToolSetOptions {
    /// Those of the tools the model reaches only through `codemode`, as an
    /// agent on another runtime does those it has its own of
    /// ([`crate::agent::scripts_only`]): file, shell and web tools alone.
    pub fn scripts_only(mut self, capabilities: AgentCapabilities) -> Self {
        self.scripts_only = capabilities;
        self
    }
}

/// What a host that serves the tools to [`ToolCaller::ExternalAgent`] reads
/// of them, as rho's runtime builder does for its own loop.
impl super::AppToolSet {
    /// The tools the agent is declared. The rest it reaches only through
    /// `codemode`.
    pub fn declared(&self) -> Vec<Arc<dyn Tool>> {
        let visibility = self.tool_visibility();
        self.inventory
            .named_tools()
            .filter(|(name, _)| visibility.is_advertised(name))
            .map(|(_, tool)| Arc::clone(tool))
            .collect()
    }

    /// Whether scripts may find and call rho's file and shell tools: where
    /// the agent's permission mode lets it run commands (`offered`), and in
    /// any other `listed`, those that read files its definition lists.
    pub fn offer_files_and_shell(&self, offered: bool, listed: AgentCapabilities) {
        self.code_mode().limit_to(move |name| {
            let tool = ToolCapability::parse(name.to_owned());
            offered || listed.contains(&tool) || !is_file_or_shell(&tool)
        });
    }

    /// The checklist its `todo` keeps, as the plan clients are sent.
    pub fn plan(&self) -> SentPlan {
        SentPlan::new(self.todo_state())
    }
}

/// How the results of the background work a tool starts reach
/// [`ToolCaller::ExternalAgent`] once its turn ended (see the daemon's
/// `acp_background`): decided as its session opens, from whether its client
/// takes the turns the daemon starts (`idle_wake: turn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleDelivery {
    /// The daemon starts a turn that delivers them, as it does for a Rho
    /// session.
    WakeTurn,
    /// They wait for the session's next prompt: nothing wakes it.
    NextPrompt,
    /// A delegated run stays open until each came, as a Rho one does.
    HoldRun,
}

impl IdleDelivery {
    /// The clause each description and instruction that tells the agent
    /// how results reach it carries, so they all say it alike.
    pub(crate) fn clause(self) -> &'static str {
        match self {
            Self::WakeTurn => "rho delivers results to you by itself: during your turn if they land while you work, or as a follow-up message if they land as your turn ends. Once you are idle, rho wakes you with a new turn that carries them, so you may end your turn to wait for a result.",
            Self::HoldRun => "rho delivers results to you by itself: during your turn if they land while you work, or as a follow-up message once your turn ended. Your run stays open until each came, so you may end your turn to wait for a result.",
            Self::NextPrompt => "rho delivers results to you by itself: during your turn if they land while you work, or as a follow-up message if they land as your turn ends. rho never wakes you while you are idle; what lands then comes ahead of the user's next message.",
        }
    }

    /// What `process` says of a service's exit: a service's exit wakes no
    /// session, whatever wakes it for a task's.
    pub(crate) fn service_clause(self) -> &'static str {
        match self {
            Self::WakeTurn => "nothing waits on it, and its exit result never wakes you: it comes with a later turn",
            Self::NextPrompt => "nothing waits on it, and its exit result is delivered the same way",
            Self::HoldRun => "nothing waits on it: it ends with your run",
        }
    }
}
