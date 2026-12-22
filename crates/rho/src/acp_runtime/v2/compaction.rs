//! The agent's own compactions of the root conversation
//! (`compaction_update`), and the message the run's host wants sent after
//! one ([`AfterCompaction`]).
//!
//! The message goes through the run's inbox, ahead of what others queued,
//! so it reaches the agent as any message sent into its turn does. If the
//! turn ends before it is sent, it stays owed to the session's next run;
//! one the agent refused goes as the next turn, as any message does. Only
//! `completed` sends it: a steer while the compaction runs would abort it.
//!
//! What the message asks for can itself fill the context. So once it is
//! sent, a further compaction sends it again only if the agent has changed
//! a file since, or was sent something else; until then it stays owed, and
//! no run prompts itself forever. Other tool calls prove nothing: a command
//! or a skill may be part of reading.

use crate::cli_runtime::{
    after_compaction::AfterCompaction, agent_event::AgentEvent, parent_messages::ParentMessageInbox,
};
use agent_client_protocol::{schema::MaybeUndefined, v2::schema as v2};
use std::collections::HashSet;

/// What the run records as the agent compacts. The agent gives no counts,
/// which a compaction event of rho's own would need.
const COMPACTED: &str = "the agent compacted its conversation";

pub(super) struct Compactions<'a> {
    after: Option<&'a mut AfterCompaction>,
    /// The compactions that completed: an agent may say so twice.
    completed: HashSet<v2::CompactionId>,
    /// The agent was sent the message, and may only have acted on it since.
    rereading: bool,
}

impl<'a> Compactions<'a> {
    /// For a run about to send its first prompt, which carries the message
    /// if it is owed.
    pub(super) fn new(after: Option<&'a mut AfterCompaction>) -> Self {
        Self {
            rereading: after.as_ref().is_some_and(|after| after.is_owed()),
            after,
            completed: HashSet::new(),
        }
    }

    /// Notes a tool call, whose updates after the first may leave its kind
    /// out.
    pub(super) fn tool_call(&mut self, call: &v2::ToolCallUpdate) {
        if matches!(
            call.kind,
            MaybeUndefined::Value(v2::ToolKind::Edit | v2::ToolKind::Delete | v2::ToolKind::Move)
        ) {
            self.rereading = false;
        }
    }

    /// The agent took a prompt: the message, which settles it, or someone
    /// else's, which gives it something new to do.
    pub(super) fn prompt_taken(&mut self) {
        if let Some(after) = &mut self.after {
            self.rereading = after.prompt_taken();
        }
    }

    /// Takes `update`: a compaction that just completed puts the message
    /// into `inbox`, and is news to record.
    pub(super) fn updated(
        &mut self,
        update: v2::CompactionUpdate,
        inbox: Option<&mut ParentMessageInbox>,
    ) -> Option<AgentEvent> {
        let completed = matches!(
            update.status,
            MaybeUndefined::Value(v2::CompactionStatus::Completed)
        );
        if !completed || !self.completed.insert(update.compaction_id) {
            return None;
        }
        if let Some(after) = &mut self.after {
            after.owe();
            if let (false, Some(inbox)) = (self.rereading, inbox) {
                inbox.put_first(after.message());
                self.rereading = true;
            }
        }
        Some(AgentEvent::Notice(COMPACTED.into()))
    }
}

#[cfg(test)]
#[path = "compaction_tests.rs"]
mod tests;
