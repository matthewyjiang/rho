//! The session's message queue, which the daemon keeps
//! ([`rho_protocol::SessionQueue`]): reading a message in full and taking one
//! out. `prompt` adds one, and what waits arrives as `DaemonView::Queue`.

use crate::tui::daemon_failure::ask_on;
use rho_protocol::{
    methods::{SessionQueueRead, SessionQueueRemove},
    ContentBlock, QueueRemoval, SessionQueueMessageParams, TurnId,
};

use super::DaemonSession;

impl DaemonSession {
    /// Whether a request about the session would reach its daemon now.
    pub(in crate::tui) fn connected(&self) -> bool {
        self.live_link().is_ok()
    }

    /// The message that waits as `turn`, in full.
    pub(in crate::tui) async fn read_queued(
        &self,
        turn: &TurnId,
    ) -> anyhow::Result<Vec<ContentBlock>> {
        let params = SessionQueueMessageParams::new(self.opened_id()?, turn.clone());
        let answer = ask_on::<SessionQueueRead>(self.live_link()?.as_ref(), &params).await?;
        Ok(answer.content)
    }

    /// Takes the message that waits as `turn` out of the queue.
    pub(in crate::tui) async fn remove_queued(
        &self,
        turn: &TurnId,
    ) -> anyhow::Result<QueueRemoval> {
        let params = SessionQueueMessageParams::new(self.opened_id()?, turn.clone());
        let answer = ask_on::<SessionQueueRemove>(self.live_link()?.as_ref(), &params).await?;
        Ok(answer.outcome)
    }
}
