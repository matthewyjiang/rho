//! The session's message queue, which the daemon keeps
//! ([`rho_protocol::SessionQueue`]): adding a message to it, reading one in
//! full and taking one out. What waits arrives as `DaemonView::Queue`.

use rho_protocol::{
    methods::{SessionPromptSent, SessionQueueRead, SessionQueueRemove},
    ContentBlock, DaemonFeature, ErrorCode, IdempotencyKey, PromptAuthor, QueueRemoval,
    SessionPromptAnswer, SessionPromptSentParams, SessionQueueMessageParams, TurnId,
};

use super::{DaemonSession, Target};
use crate::tui::daemon_failure::DaemonFailure;

/// A prompt whose answer never came, as when the daemon was killed: it may
/// have been saved. The same content sent again goes under the same key, so
/// it does not run twice.
pub(super) struct Unconfirmed {
    pub(super) content: Vec<ContentBlock>,
    pub(super) key: IdempotencyKey,
}

/// The prompt is one whose answer never came, and its turn had begun by then.
#[derive(Debug, thiserror::Error)]
#[error("that message was already sent; send it again to repeat it")]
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

    /// Whether a request about the session would reach its daemon now.
    pub(in crate::tui) fn connected(&self) -> bool {
        self.live_link().is_ok()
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

    /// Whether the answer to a prompt never came, and its text is still the
    /// person's to send.
    pub(in crate::tui) fn has_unconfirmed(&self) -> bool {
        self.unconfirmed.is_some()
    }

    pub(in crate::tui) fn forget_unconfirmed(&mut self) {
        self.unconfirmed = None;
    }

    /// Asks what became of the prompt whose answer never came: nothing, when
    /// the daemon doesn't know it.
    pub(in crate::tui) async fn settle_unconfirmed(
        &mut self,
    ) -> anyhow::Result<Option<SessionPromptAnswer>> {
        let Some(sent) = &self.unconfirmed else {
            return Ok(None);
        };
        let params = SessionPromptSentParams::new(self.opened_id()?, sent.key.clone());
        let answer = self.live_link()?.ask::<SessionPromptSent>(&params).await?;
        if answer.answer.is_some() {
            self.unconfirmed = None;
        }
        Ok(answer.answer)
    }

    /// The key to send `content` under, and whether it went under it before.
    pub(super) fn prompt_key(&mut self, content: &[ContentBlock]) -> (IdempotencyKey, bool) {
        match self.unconfirmed.take() {
            Some(sent) if sent.content == content => (sent.key, true),
            _ => (IdempotencyKey::new(uuid::Uuid::new_v4().to_string()), false),
        }
    }
}

/// Whether the daemon may have saved a prompt that failed with `error`. One
/// that stops may have saved it before it refused it.
pub(super) fn may_have_saved(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<DaemonFailure>()
        .is_some_and(|failure| {
            failure.was_unanswered() || failure.error_code() == Some(ErrorCode::DaemonStopping)
        })
}

#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;
