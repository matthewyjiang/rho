//! The agent's own compactions of the root conversation
//! (`compaction_update`), and the message the run's host wants sent after
//! one ([`AfterCompaction`]).
//!
//! Claude Code says twice that a compaction completed: as its summary is
//! written, and once the compacted conversation is in place. A steer
//! between the two could interrupt it, so the message is owed from the
//! first and sent on the second, or, from an agent that says it once, as
//! the agent goes on: its next text, thought or new tool
//! call.
//!
//! The message goes through the run's inbox, ahead of what others queued,
//! so it reaches the agent as any message sent into its turn does. If the
//! run ends before it is sent, it stays owed to the session's next run; one
//! the agent refused goes as the next turn, as any message does.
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
    /// The compactions that completed.
    completed: HashSet<v2::CompactionId>,
    /// The message is to be sent once the agent goes on from a compaction.
    due: bool,
    /// The agent was sent the message, and may only have acted on it since.
    rereading: bool,
}

impl<'a> Compactions<'a> {
    /// For a run about to send its first prompt, which carries the message
    /// if it is owed and the prompt is no command.
    pub(super) fn new(after: Option<&'a mut AfterCompaction>) -> Self {
        Self {
            rereading: after.as_ref().is_some_and(|after| after.is_going_out()),
            after,
            completed: HashSet::new(),
            due: false,
        }
    }

    /// The agent went on with its turn, so a compaction before it is in
    /// place: puts a message that is due into `inbox`.
    pub(super) fn went_on(&mut self, inbox: Option<&mut ParentMessageInbox>) {
        if let (true, Some(after), Some(inbox)) = (self.due, &mut self.after, inbox) {
            inbox.put_first(after.message());
            self.due = false;
            self.rereading = true;
        }
    }

    /// Notes a tool call, whose updates after the first may leave its kind
    /// out. Only a new one says the agent went on: background work from
    /// before a compaction may end at any time.
    pub(super) fn tool_call(
        &mut self,
        call: &v2::ToolCallUpdate,
        inbox: Option<&mut ParentMessageInbox>,
    ) {
        if matches!(
            call.status,
            MaybeUndefined::Value(v2::ToolCallStatus::Pending)
        ) {
            self.went_on(inbox);
        }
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
            // One taken after the summary was written is still in the
            // conversation.
            self.due &= !self.rereading;
        }
    }

    /// Takes `update`: a compaction that completed is news to record the
    /// first time the agent says so, and in place the second.
    pub(super) fn updated(
        &mut self,
        update: v2::CompactionUpdate,
        inbox: Option<&mut ParentMessageInbox>,
    ) -> Option<AgentEvent> {
        let completed = matches!(
            update.status,
            MaybeUndefined::Value(v2::CompactionStatus::Completed)
        );
        if !completed {
            return None;
        }
        if !self.completed.insert(update.compaction_id) {
            self.went_on(inbox);
            return None;
        }
        if let Some(after) = &self.after {
            after.owe();
            self.due = !self.rereading && !after.defer_to_next_run;
        }
        Some(AgentEvent::Notice(COMPACTED.into()))
    }
}

#[cfg(test)]
#[path = "compaction_tests.rs"]
mod tests;
