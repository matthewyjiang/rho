//! A daemon session a handoff moved from Rho's loop to an agent on another
//! runtime (see `session/engine_change.rs`): the same id and file, whose
//! turns from the handoff on the session's agent runs there, or that
//! runtime's own (`HandoffAgent`), as in a session created on it. Its transcript shows what Rho's loop ran up to
//! the handoff, from the file, then what the agent showed since, from its
//! attach journal. The agent's first run starts a conversation of its own,
//! from the handoff's summary, which that run's prompt carries ahead of the
//! person's.

use std::path::Path;

use rho_protocol::ContextHandoff;

use super::Feed;
use rho_sessions::{
    app::{session_events::LiveEvents, session_runtime::NoTools},
    session::tree::ProjectedMessage,
};

/// Publishes `rows`, what a handed-off session saved in `workspace` showed
/// through its handoff, to `feed`, as the saved transcript a reopened Rho
/// session's feed starts with. Its calls show as saved, with no tool of
/// Rho's to describe them now.
pub(in crate::app::daemon_host::sessions) fn publish_earlier(
    feed: &Feed,
    rows: &[ProjectedMessage],
    workspace: &Path,
) {
    let tools = NoTools::new();
    if let Some(turn) = LiveEvents::without_tools(workspace).replay(rows, workspace, tools.view()) {
        feed.end_turn(turn);
    }
}

/// What the first prompt of the agent's conversation carries ahead of the
/// person's after `handoff` moved the session to the agent's runtime: the
/// summary it wrote, and what wrote it. `None` for a handoff that wrote no
/// summary.
pub(super) fn summary_preamble(handoff: &ContextHandoff) -> Option<String> {
    let summary = handoff.summary.as_deref()?;
    let runtime = rho_other_agents::agent_runtime::AgentRuntime::try_from(handoff.from.runtime)
        .map_or(
            "another runtime",
            rho_other_agents::agent_runtime::AgentRuntime::display_name,
        );
    let from = match &handoff.from.model {
        Some(model) => format!("{runtime} · {}", model.model),
        None => runtime.to_owned(),
    };
    Some(format!(
        "<handoff_summary from=\"{from}\">\n{summary}\n</handoff_summary>"
    ))
}

#[cfg(test)]
#[path = "handed_off_tests.rs"]
mod tests;
