//! The session's message queue, which the daemon keeps
//! ([`rho_protocol::SessionQueue`]): adding a message to it, reading one in
//! full and taking one out. What waits arrives as `DaemonView::Queue`.

use rho_protocol::{
    methods::{SessionQueueRead, SessionQueueRemove},
    ContentBlock, DaemonFeature, ErrorCode, IdempotencyKey, PromptAuthor, QueueRemoval,
    SessionQueueMessageParams, TurnId,
};

use super::{DaemonSession, Target};
use crate::tui::daemon_failure::DaemonFailure;

/// A prompt whose answer never came, as when the daemon was killed: it may
/// have been saved. The same content sent again goes under the same key, so
/// it does not run twice.
pub(super) struct Unconfirmed {
    content: Vec<ContentBlock>,
    key: IdempotencyKey,
}

/// The prompt is one whose answer never came, and its turn had begun by then.
#[derive(Debug, thiserror::Error)]
#[error("that message was already sent")]
pub(in crate::tui) struct AlreadySent;

impl DaemonSession {
    /// Whether messages can wait in the daemon. One the TUI is not connected
    /// to now is taken to be able to.
    pub(in crate::tui) fn keeps_messages(&self) -> bool {
        match &*self.target.borrow() {
            Target::Attached { link, .. } => link.names(DaemonFeature::PromptQueue),
            Target::Unopened | Target::Reconnecting | Target::Ended => true,
        }
    }

    /// Sends `content` for the session's next turn: it waits in the daemon
    /// while one is under way, and starts one at once if that just ended.
    /// Otherwise as [`Self::prompt`], but the session's persistent reasoning
    /// is whatever it is once the message runs.
    pub(in crate::tui) async fn queue_message(
        &mut self,
        content: Vec<ContentBlock>,
    ) -> anyhow::Result<()> {
        self.catch_up().await;
        self.send_prompt(content, PromptAuthor::Person, /*pinned*/ None)
            .await
    }

    /// The message that waits as `turn`, in full.
    pub(in crate::tui) async fn read_queued(
        &self,
        turn: &TurnId,
    ) -> anyhow::Result<Vec<ContentBlock>> {
        let params = SessionQueueMessageParams::new(self.opened_id()?, turn.clone());
        let answer = self.live_link()?.ask::<SessionQueueRead>(&params).await?;
        Ok(answer.content)
    }

    /// Takes the message that waits as `turn` out of the queue.
    pub(in crate::tui) async fn remove_queued(
        &self,
        turn: &TurnId,
    ) -> anyhow::Result<QueueRemoval> {
        let params = SessionQueueMessageParams::new(self.opened_id()?, turn.clone());
        let answer = self.live_link()?.ask::<SessionQueueRemove>(&params).await?;
        Ok(answer.outcome)
    }

    /// The key to send `content` under, and whether it went under it before.
    pub(super) fn prompt_key(&mut self, content: &[ContentBlock]) -> (IdempotencyKey, bool) {
        match self.unconfirmed.take() {
            Some(sent) if sent.content == content => (sent.key, true),
            _ => (IdempotencyKey::new(uuid::Uuid::new_v4().to_string()), false),
        }
    }

    /// Notes the prompt of `content` sent under `key` when `error` leaves
    /// open whether the daemon has it. One that stops may have saved it
    /// before it refused it.
    pub(super) fn note_unconfirmed(
        &mut self,
        content: Vec<ContentBlock>,
        key: IdempotencyKey,
        error: &anyhow::Error,
    ) {
        let failure = error.downcast_ref::<DaemonFailure>();
        if failure.is_some_and(|failure| {
            failure.was_unanswered() || failure.error_code() == Some(ErrorCode::DaemonStopping)
        }) {
            self.unconfirmed = Some(Unconfirmed { content, key });
        }
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;
