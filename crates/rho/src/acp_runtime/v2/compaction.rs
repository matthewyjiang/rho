//! The agent's own compactions of the root conversation
//! (`compaction_update`), and the message the run's host wants sent after
//! one ([`AfterCompaction`]).
//!
//! The message goes through the run's inbox, ahead of what others queued,
//! so it reaches the agent as any message does: in the turn that compacted,
//! or as the next one. Only `completed` sends it: a steer while the
//! compaction runs would abort it.
//!
//! What the message asks for can itself fill the context. So once it is
//! sent, a further compaction sends it again only if the agent has worked
//! since, by a tool call that did more than look; until then the message
//! stays owed to the session's next run, and no run prompts itself forever.

use crate::cli_runtime::{
    after_compaction::AfterCompaction, agent_event::AgentEvent, parent_messages::ParentMessageInbox,
};
use agent_client_protocol::{schema::MaybeUndefined, v2::schema as v2};
use std::collections::HashSet;

/// What the run records as the agent compacts. The agent gives no counts,
/// which a compaction event of rho's own would need.
const COMPACTED: &str = "the agent compacted its conversation";

pub(super) struct Compactions<'a> {
    after: Option<&'a AfterCompaction>,
    /// The compactions that completed: an agent may say so twice.
    completed: HashSet<v2::CompactionId>,
    /// The agent was sent the message, and has only looked at things since.
    rereading: bool,
}

impl<'a> Compactions<'a> {
    /// For a run about to send its first prompt, which carries the message
    /// if it is owed.
    pub(super) fn new(after: Option<&'a AfterCompaction>) -> Self {
        Self {
            after,
            completed: HashSet::new(),
            rereading: after.is_some_and(AfterCompaction::is_owed),
        }
    }

    /// Notes a tool call, whose updates after the first may leave its kind
    /// out.
    pub(super) fn tool_call(&mut self, call: &v2::ToolCallUpdate) {
        if let MaybeUndefined::Value(kind) = &call.kind {
            // A command may only print a file, so it counts as looking.
            let looks = matches!(
                kind,
                v2::ToolKind::Read
                    | v2::ToolKind::Search
                    | v2::ToolKind::Fetch
                    | v2::ToolKind::Think
                    | v2::ToolKind::Execute
                    | v2::ToolKind::SwitchMode
            );
            self.rereading &= looks;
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
        if let Some(after) = self.after {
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
