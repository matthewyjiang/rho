//! The work an agent goes on with after its prompted turn ends: what its
//! root session's states list as `background`, and the turns it starts on
//! its own to report what that work did. The run keeps the agent while
//! either may come, so its answer is the agent's last word, not a
//! placeholder such as "the subagent has not reported back yet".
//!
//! Recorded against claude-agent-acp 0.114.0 (Claude Code 2.1.334):
//! - Every root state lists the work: a background command as its
//!   `terminal`, a background subagent as its `subagent`.
//! - When an item ends, Claude starts a turn of its own to report it
//!   (`running`, its reply, `idle`), also for an item that ended while a
//!   turn ran. Its `running` came 0.49 to 0.75 s after the list emptied
//!   (Haiku, Sonnet, Opus; n=4), with that turn's first output, so nothing
//!   earlier announces it. A model that read the result itself starts none.
//!
//! So the run waits while work is listed, up to [`BACKGROUND_BUDGET`], and
//! once an item ended, [`FOLLOW_UP_WAIT`] for the turn that reports it. A
//! turn that starts settles what was owed. Both are tripwires: real use that
//! hits them means remeasuring.

use agent_client_protocol::v2::schema as v2;
use std::time::Duration;
use tokio::time::Instant;

/// How long the run keeps the agent for its background work, counted from
/// the end of the prompted turn: Claude Code 2.1.334's longest foreground
/// Bash timeout (`BASH_MAX_TIMEOUT_MS`, default 600000 ms), so background
/// work gets as long as one command could take in the foreground. A command
/// that never exits, such as a dev server, holds the run this long.
pub(super) const BACKGROUND_BUDGET: Duration = Duration::from_secs(600);

/// How long the run waits for the turn that reports an ended item to start:
/// 40 times the largest gap measured (0.75 s), for a slow first output.
pub(super) const FOLLOW_UP_WAIT: Duration = Duration::from_secs(30);

/// The root session's background work, as its states report it.
#[derive(Default)]
pub(super) struct Background {
    /// The latest list, each item described.
    listed: Vec<String>,
    /// The session's latest state is foreground work.
    running: bool,
    /// An item ended since the last turn started: the agent may start a
    /// turn to report it.
    owed: bool,
    budget: Option<Instant>,
    follow_up: Option<Instant>,
}

/// Why the run stops keeping the agent.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Expired {
    /// No turn came to report the work that ended.
    NoFollowUp,
    /// The work outlived [`BACKGROUND_BUDGET`]; what still ran.
    Budget { still: Vec<String> },
}

impl Background {
    /// Reads a state of the root session.
    pub(super) fn observe(&mut self, state: &v2::StateUpdate) {
        let running = matches!(
            state,
            v2::StateUpdate::Running(_) | v2::StateUpdate::RequiresAction(_)
        );
        // A turn that starts takes what was owed.
        if running && !self.running {
            self.owed = false;
            self.follow_up = None;
        }
        self.running = running;
        // An agent that reports no list is not known to run anything.
        let listed: Vec<String> = state
            .background()
            .unwrap_or_default()
            .iter()
            .map(describe)
            .collect();
        if self.listed.iter().any(|item| !listed.contains(item)) {
            self.owed = true;
        }
        self.listed = listed;
    }

    /// The session is idle with no prompt of the run's outstanding: until
    /// when the run keeps the agent, or `None` when it is done.
    pub(super) fn idle(&mut self, now: Instant) -> Option<Instant> {
        if self.listed.is_empty() && !self.owed {
            return None;
        }
        self.budget.get_or_insert(now + BACKGROUND_BUDGET);
        if self.listed.is_empty() {
            self.follow_up.get_or_insert(now + FOLLOW_UP_WAIT);
        } else {
            self.follow_up = None;
        }
        self.deadline()
    }

    /// When the run stops keeping the agent, unless the agent goes on.
    pub(super) fn deadline(&self) -> Option<Instant> {
        match (self.budget, self.follow_up) {
            (Some(budget), Some(follow_up)) => Some(budget.min(follow_up)),
            (budget, follow_up) => budget.or(follow_up),
        }
    }

    /// Why the run stops at `now`, its [`Self::deadline`].
    pub(super) fn expired(&self, now: Instant) -> Expired {
        if self.budget.is_some_and(|budget| now >= budget) {
            let turn = self
                .running
                .then(|| "a turn the agent started on its own".to_owned());
            return Expired::Budget {
                still: turn.into_iter().chain(self.listed.clone()).collect(),
            };
        }
        Expired::NoFollowUp
    }

    /// The run prompted the agent: what it waited on starts over.
    pub(super) fn prompted(&mut self) {
        self.budget = None;
        self.follow_up = None;
    }
}

fn describe(work: &v2::BackgroundWork) -> String {
    match work {
        v2::BackgroundWork::Terminal(terminal) => format!("command {}", terminal.terminal_id),
        v2::BackgroundWork::ToolCall(call) => format!("tool call {}", call.tool_call_id),
        v2::BackgroundWork::Subagent(subagent) => format!("subagent {}", subagent.session_id),
        v2::BackgroundWork::Other(other) => format!("{} work", other.kind),
        _ => "background work".to_owned(),
    }
}

#[cfg(test)]
#[path = "background_tests.rs"]
mod tests;
