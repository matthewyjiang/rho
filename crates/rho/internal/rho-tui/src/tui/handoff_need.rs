//! Whether a daemon session holds conversation a model switch would hand
//! off, as far as its events say: something was said since it opened, or
//! since its last handoff completed. The daemon hands off only when a
//! model reply follows what a handoff keeps; this errs the other way, so a
//! prompt that never got a reply still counts, and the TUI asks before a
//! switch it then makes as a plain one, never the reverse.

use rho_protocol::{CompactionId, CompactionStatus, SessionEvent};

/// Reads a session's events, replayed or live, for [`Self::has_conversation`].
#[derive(Debug, Default)]
pub(super) struct HandoffNeed {
    /// Whether anything was said since the session opened or its last
    /// handoff completed.
    said: bool,
    /// The compaction of the handoff under way, whose completion leaves
    /// only a summary.
    handoff: Option<CompactionId>,
}

impl HandoffNeed {
    pub(super) fn observe(&mut self, event: &SessionEvent) {
        match event {
            SessionEvent::UserMessage { .. }
            | SessionEvent::AgentMessageChunk { .. }
            | SessionEvent::ThoughtChunk { .. }
            | SessionEvent::ToolCall(_) => self.said = true,
            SessionEvent::Handoff { compaction, .. } => self.handoff = Some(compaction.clone()),
            SessionEvent::Compaction { id, status } if self.handoff.as_ref() == Some(id) => {
                match status {
                    CompactionStatus::Started { .. } => {}
                    CompactionStatus::Completed { .. } => {
                        self.said = false;
                        self.handoff = None;
                    }
                    // Cancelled, failed, or an end this TUI does not know:
                    // the conversation stays.
                    _ => self.handoff = None,
                }
            }
            _ => {}
        }
    }

    /// Whether a switch to another model would hand conversation off.
    pub(super) fn has_conversation(&self) -> bool {
        self.said
    }
}

#[cfg(test)]
#[path = "handoff_need_tests.rs"]
mod tests;
