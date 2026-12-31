//! A daemon session a handoff moved from Rho's loop to an agent on another
//! runtime (see `session/engine_change.rs`): the same id and file, whose
//! turns from the handoff on the session's agent runs there, or that
//! runtime's own (`HandoffAgent`), as in a session created on it. Its transcript shows what Rho's loop ran up to
//! the handoff, from the file, then what the agent showed since, from its
//! attach journal. The agent's first run starts a conversation of its own,
//! from the handoff's summary, which that run's prompt carries ahead of the
//! person's, with the prompts the old model never answered.

use std::path::Path;

use rho_other_agents::{
    cli_runtime::{CliPrompt, PromptBlock},
    permission::PermissionMode,
};
use rho_protocol::{ContextHandoff, HandoffSide, ModelRef};
use rho_sdk::UserInput;

use super::Feed;
use rho_sessions::{
    app::{
        session_events::{unanswered_prompts, LiveEvents},
        session_runtime::{AgentsSession, NoTools},
    },
    session::tree::ProjectedMessage,
    session_environment::SessionEnvironment,
    usage::Ledger,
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

/// The session as it leaves its agent for Rho's loop.
impl super::AcpTurns {
    /// What it hands over, `environment` being the session's.
    pub(in crate::app::daemon_host::sessions) fn leaving<'a>(
        &'a self,
        environment: &'a SessionEnvironment,
        ledger: Ledger,
    ) -> AgentsSession<'a> {
        AgentsSession {
            stored: &self.file,
            history: &self.history,
            conversation: self.agent_session.clone(),
            model: self.agent.agent().artifact_identity().model,
            environment,
            ledger,
        }
    }

    /// The mode its turns run in.
    pub(in crate::app::daemon_host::sessions) fn permission_mode(&self) -> PermissionMode {
        self.agent.permission_mode()
    }

    /// What runs it, as a handoff names the side it leaves.
    pub(in crate::app::daemon_host::sessions) fn side(&self) -> HandoffSide {
        let model = ModelRef {
            provider: self.model.provider.clone(),
            model: self.model.model.clone(),
        };
        HandoffSide::new(self.runtime().into(), Some(model))
    }
}

/// What the first run of the agent's conversation carries ahead of its
/// prompt: sent until a run starts that conversation.
pub(super) struct Seed {
    /// See [`summary_preamble`].
    summary: Option<String>,
    /// The prompts the old model never answered, as after a turn that failed
    /// out of usage, oldest first. The summary leaves the last one out.
    unanswered: Vec<CliPrompt>,
}

impl Seed {
    /// Of a session `handoff` moved, which showed `rows` through it.
    pub(super) fn of(handoff: &ContextHandoff, rows: &[ProjectedMessage]) -> Self {
        Self {
            summary: summary_preamble(handoff),
            unanswered: unanswered_prompts(rows)
                .into_iter()
                .filter_map(|blocks| UserInput::content(blocks.to_vec()).ok())
                .filter_map(|prompt| CliPrompt::from_user_input(&prompt).ok())
                .collect(),
        }
    }

    /// What goes ahead of the run's prompt `sent`, which may be the last of
    /// the unanswered ones, sent again; `None` for nothing.
    pub(super) fn ahead_of(&self, sent: &CliPrompt) -> Option<String> {
        let unanswered = match self.unanswered.split_last() {
            Some((last, earlier)) if says(sent, last) => earlier,
            _ => &self.unanswered,
        };
        let messages = unanswered
            .iter()
            .map(|prompt| format!("<message>\n{}\n</message>\n", written(prompt)))
            .collect::<String>();
        let unanswered = (!messages.is_empty()).then(|| {
            format!(
                "<unanswered_messages>\nThe previous model failed before it answered these \
                 messages, oldest first. Nobody has acted on them yet; take them into account \
                 with the next message.\n{messages}</unanswered_messages>"
            )
        });
        let parts: Vec<_> = self.summary.clone().into_iter().chain(unanswered).collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }
}

/// Whether `sent` ends in all `prompt` says: the model's copy of a prompt has
/// lines of Rho's above the person's, such as the time.
fn says(sent: &CliPrompt, prompt: &CliPrompt) -> bool {
    let (sent, prompt) = (written(sent), written(prompt));
    sent.strip_suffix(&prompt)
        .is_some_and(|above| above.is_empty() || above.ends_with('\n'))
}

/// The text of `prompt`, word for word, and how many images it had.
fn written(prompt: &CliPrompt) -> String {
    let (mut lines, mut images) = (Vec::new(), 0);
    for block in prompt.blocks() {
        match block {
            PromptBlock::Text { text } => lines.push(text.clone()),
            PromptBlock::Image { .. } => images += 1,
        }
    }
    if images > 0 {
        lines.push(format!("(images left out here: {images})"));
    }
    lines.join("\n")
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
