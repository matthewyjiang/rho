//! In the private chat with the bot, whose person is sent only what
//! `message_channel` holds: which turns ended without sending anything, so
//! that a note says so below what the model wrote instead.

use std::{collections::HashSet, path::Path};

use rho_protocol::{
    AnswerStop, PastEnd, SessionEvent, ToolCallId, ToolCallUpdate, ToolStatus, TurnOutcome,
};

use crate::tools::message_channel::TOOL_NAME;

/// What the chat's turn under way sent.
#[derive(Default)]
pub(super) struct UnsentAnswer {
    calls: HashSet<ToolCallId>,
    sent: bool,
}

impl UnsentAnswer {
    /// For a session that works in `workspace`; `None` for all but the chat.
    pub(super) fn of(workspace: &Path) -> Option<Self> {
        let home = crate::paths::rho_dir().ok()?;
        let place = crate::paths::bot_place(workspace, &home)?;
        (place == crate::paths::BotPlace::Chat).then(Self::default)
    }

    /// Whether `event` ends a turn that answered and sent nothing.
    pub(super) fn ends_unsent(&mut self, event: &SessionEvent) -> bool {
        let answered = match event {
            SessionEvent::ToolCall(update) => {
                self.call(update);
                return false;
            }
            SessionEvent::PastTurnEnd { end, .. } => *end == PastEnd::Answered,
            SessionEvent::TurnEnded { outcome, .. } => matches!(
                outcome,
                TurnOutcome::Answered { stop, .. } if *stop != AnswerStop::Command
            ),
            _ => return false,
        };
        let Self { sent, .. } = std::mem::take(self);
        answered && !sent
    }

    fn call(&mut self, update: &ToolCallUpdate) {
        if update.title.as_deref() == Some(TOOL_NAME) {
            self.calls.insert(update.id.clone());
        }
        self.sent |=
            update.status == Some(ToolStatus::Completed) && self.calls.contains(&update.id);
    }
}

#[cfg(test)]
#[path = "unsent_answer_tests.rs"]
mod tests;
