//! The subagents a daemon's end took from the session that started them
//! (see `app::lost_work`). A subagent runs in the daemon, so none outlives
//! it. One that finished before is told with its result, as it would have
//! been; one the daemon's end cut off, with what the parent can still do.

use std::path::PathBuf;

use rho_sdk::SessionId;
use rho_tools::tool::truncate;

use crate::notification_format::join_budgeted_sections;
use crate::{
    session::SessionPersistence,
    tools::agent::{SubagentNotification, SubagentSnapshot},
};
use rho_other_agents::context_fence::MODEL_NOTIFICATION_BYTES;
use rho_other_agents::{
    agent_runtime::AgentRuntime,
    subagent::{self, RecordedRuntime, RunState, RunStatus},
};

/// The most of one task a notice quotes: a title, or the start of a prompt.
const TASK_BYTES: usize = 256;

/// What became of a lost subagent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SubagentEnd {
    /// The daemon ended it as it stopped or restarted.
    ByDaemon,
    /// The daemon ended without ending it, as in a crash.
    OutOfSight,
    /// It ended in this state before the daemon did.
    Finished(RunState),
}

/// One subagent its parent has yet to be told of.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LostSubagent {
    pub(crate) run: String,
    pub(crate) task: String,
    /// The session it was recorded under, when it had one.
    pub(crate) session: Option<SessionId>,
    /// It waits for the session's next turn and wakes nobody: a client asked
    /// that results do, an idle unload or a turn left it untold, or no
    /// restart handed it over.
    pub(crate) held: bool,
    pub(crate) end: SubagentEnd,
    /// `None` until read, and for a run whose file is gone.
    pub(crate) saved: Option<SavedRun>,
}

/// What a run last wrote of itself.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SavedRun {
    pub(crate) status: RunStatus,
    /// The file that holds `status`, the whole result with it.
    pub(crate) file: PathBuf,
}

impl LostSubagent {
    /// Takes in what its run wrote, which knows better how it ended: the
    /// daemon may have died before it noted that.
    pub(crate) fn set_saved(&mut self, saved: SavedRun) {
        self.end = match (saved.status.state, self.end) {
            (state @ (RunState::Ok | RunState::Error), _) => SubagentEnd::Finished(state),
            (RunState::Stopped, SubagentEnd::OutOfSight) => SubagentEnd::ByDaemon,
            (
                RunState::Stopped | RunState::Queued | RunState::Starting | RunState::Running,
                end,
            ) => end,
        };
        self.saved = Some(saved);
    }

    fn status(&self) -> Option<&RunStatus> {
        self.saved.as_ref().map(|saved| &saved.status)
    }

    /// The session its conversation continues in: only Rho's own runs keep
    /// one there.
    fn conversation(&self) -> Option<&SessionId> {
        let is_rho = matches!(
            self.status()?.runtime,
            None | Some(RecordedRuntime::Known(AgentRuntime::Rho))
        );
        self.session.as_ref().filter(|_| is_rho)
    }

    /// The line that says where all of its result is.
    pub(crate) fn kept_in(&self) -> String {
        match (self.conversation(), &self.saved, &self.session) {
            (Some(session), _, _) => format!("session: {session}"),
            (None, Some(saved), _) => format!("result file: {}", saved.file.display()),
            (None, None, Some(session)) => {
                format!("its result could not be read; `sessions read` may show it in {session}")
            }
            (None, None, None) => "its result could not be read".to_owned(),
        }
    }

    pub(crate) fn agent_id(&self) -> &str {
        let agent = self.status().and_then(|status| status.agent_id.as_deref());
        agent.unwrap_or("agent")
    }

    /// The result of the run, which ended in `state`, as its end would have
    /// delivered it.
    pub(crate) fn result(&self, state: RunState) -> SubagentNotification {
        let status = RunStatus {
            state,
            ..self.status().cloned().unwrap_or_default()
        };
        let elapsed = status.elapsed_duration(subagent::unix_now_secs());
        SubagentNotification {
            snapshot: SubagentSnapshot {
                id: self.run.clone(),
                agent_id: self.agent_id().to_owned(),
                title: status.title.clone().or_else(|| Some(self.task.clone())),
                elapsed: elapsed.unwrap_or_default(),
                status,
                done: true,
                prior_notices: Vec::new(),
                // One that was not saved has no record that names it.
                persistence: SessionPersistence::Saved,
            },
        }
    }

    fn entry(&self) -> String {
        let mut entry = format!(
            "agent {} ({})\ntask: {}",
            self.run,
            self.agent_id(),
            truncate(self.task.clone(), TASK_BYTES)
        );
        if let Some(session) = self.conversation() {
            entry.push_str(&format!("\nsession: {session}"));
        }
        if let Some(worktree) = self.status().and_then(|status| status.worktree.as_ref()) {
            entry.push_str(&format!(
                "\nworktree: {} on branch {}",
                worktree.path.display(),
                worktree.branch
            ));
        }
        entry
    }
}

/// What the model reads of those of `subagents` the daemon's end cut off;
/// `None` without one.
pub(crate) fn cut_off_prompt(subagents: &[&LostSubagent]) -> Option<String> {
    const HEADER: &str = "[agent notification]\n\n";
    const FOOTER: &str = "`agents` no longer knows these ids. What a subagent with a session did so far is saved there: `sessions read` shows it, and `sessions prompt` lets it go on. Start one without a session again if you still need it. First check what it already changed, and whether it may be what ended the daemon. This is an automated notification, not a user message.";
    let groups = [
        (
            SubagentEnd::ByDaemon,
            "Rho's daemon stopped or restarted and ended these subagents before they finished:",
        ),
        (
            SubagentEnd::OutOfSight,
            "Rho's daemon ended unexpectedly, and these subagents with it, before they finished. A command one was running may still run:",
        ),
    ];
    let cut_off = |end| subagents.iter().filter(move |subagent| subagent.end == end);
    let groups: Vec<_> = groups
        .into_iter()
        .filter(|(end, _)| cut_off(*end).next().is_some())
        .collect();
    let words: usize = groups.iter().map(|(_, before)| before.len() + 4).sum();
    let room = MODEL_NOTIFICATION_BYTES.saturating_sub(HEADER.len() + FOOTER.len() + words);
    let share = room.checked_div(groups.len())?;
    let paragraphs: Vec<_> = groups
        .iter()
        .map(|(end, before)| {
            let entries = join_budgeted_sections(
                cut_off(*end).map(|subagent| subagent.entry()),
                "\n\n",
                share,
                |left_out| format!("... {left_out} more subagent(s) left out"),
            );
            format!("{before}\n\n{entries}\n\n")
        })
        .collect();
    Some(format!("{HEADER}{}{FOOTER}", paragraphs.concat()))
}

#[cfg(test)]
#[path = "lost_subagents_tests.rs"]
mod tests;
