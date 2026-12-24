//! Whose loop calls a tool set's tools, and how results reach it.

/// Whose loop calls a tool set's tools, which decides the tools that only
/// rho's own loop can use.
///
/// The two gate `watch_pull_request`, whose news only a turn the daemon
/// starts delivers, differently: a Rho loop gets it with the pull request
/// inbox, which its host gives only a session the daemon wakes, so the
/// inbox's presence is the gate; an external agent gets the inbox, for the
/// link tools, either way, so its [`IdleDelivery`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ToolCaller {
    /// Rho's own loop: it gets the orchestration tools (`codemode`,
    /// `tool_search`), recall of the tool results its compaction elided,
    /// and `watch_pull_request`, whose news starts the session's turns,
    /// with the pull request inbox.
    #[default]
    RhoLoop,
    /// An agent on another runtime that rho serves the tools to over MCP:
    /// it orchestrates and compacts on its own, so it gets neither the
    /// orchestration tools nor recall. It gets `watch_pull_request` only
    /// where the daemon wakes it ([`IdleDelivery::WakeTurn`]). The results
    /// of the background work its tools start reach it as
    /// [`IdleDelivery::clause`] says.
    ExternalAgent(IdleDelivery),
}

/// How the results of the background work a tool starts reach
/// [`ToolCaller::ExternalAgent`] once its turn ended (see the daemon's
/// `acp_background`): decided as its session opens, from whether its client
/// takes the turns the daemon starts (`idle_wake: turn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IdleDelivery {
    /// The daemon starts a turn that delivers them, as it does for a Rho
    /// session.
    WakeTurn,
    /// They wait for the session's next prompt: nothing wakes it.
    NextPrompt,
}

impl IdleDelivery {
    /// The clause each description and instruction that tells the agent
    /// how results reach it carries, so they all say it alike.
    pub(crate) fn clause(self) -> &'static str {
        match self {
            Self::WakeTurn => "rho delivers results to you by itself: during your turn if they land while you work, or as a follow-up message if they land as your turn ends. Once you are idle, rho wakes you with a new turn that carries them, so you may end your turn to wait for a result.",
            Self::NextPrompt => "rho delivers results to you by itself: during your turn if they land while you work, or as a follow-up message if they land as your turn ends. rho never wakes you while you are idle; what lands then comes ahead of the user's next message.",
        }
    }

    /// What `process` says of a service's exit: a service's exit wakes no
    /// session, whatever wakes it for a task's.
    pub(crate) fn service_clause(self) -> &'static str {
        match self {
            Self::WakeTurn => "nothing waits on it, and its exit result never wakes you: it comes with a later turn",
            Self::NextPrompt => "nothing waits on it, and its exit result is delivered the same way",
        }
    }
}
