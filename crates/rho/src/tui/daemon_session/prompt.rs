//! Sending the session a prompt, so that the daemon runs it once: also when
//! its answer never comes and the person sends it again.

use std::sync::Arc;

use rho_protocol::{
    methods::SessionPromptSent, ContentBlock, IdempotencyKey, PromptAuthor, SessionPromptAnswer,
    SessionPromptSentParams,
};
use tokio::sync::oneshot;

use super::{follow::Follow, DaemonSession, Following, LOST, NOT_OPENED};
use crate::{
    app::daemon_client::Link,
    tui::{daemon_failure::DaemonFailure, persistent_command::PromptMode},
};

/// A person's prompt whose answer never came, as when the daemon was killed: it may
/// have been saved. The same content sent again goes under the same key, so
/// it does not run twice.
pub(super) struct Unconfirmed {
    content: Vec<ContentBlock>,
    key: IdempotencyKey,
}

impl DaemonSession {
    /// Starts a turn of `content` in the opened session, or, for a person's
    /// while another client's turn is under way, has it wait in the session's
    /// queue. Once this returns, the views of what the daemon sent before it
    /// answered, such as the turn's start, are waiting for
    /// [`Self::take_views`], and the session is saved: the daemon answers
    /// once the turn, or the queue, saved the prompt.
    pub(in crate::tui) async fn prompt(
        &mut self,
        content: Vec<ContentBlock>,
        author: PromptAuthor,
        persistent: PromptMode,
    ) -> anyhow::Result<()> {
        // The app opens a new session first (`ensure_daemon_session`), so a
        // failure reads as the open's own.
        if self.is_draft() {
            anyhow::bail!(NOT_OPENED);
        }
        let pinned = if persistent.requires_confirmation() {
            let link = self.live_link()?;
            let fence = self
                .requests
                .as_ref()
                .expect("attached session has requests")
                .fence()?;
            self.await_answer(fence).await?;
            Some(link)
        } else {
            None
        };
        self.catch_up().await;
        // A reset can arrive in pieces. Do not submit against the old
        // selection until the daemon confirms it or finishes without it.
        while let Following::Attached(attachment) = &mut self.following {
            if !attachment.events.awaiting_persistent {
                break;
            }
            anyhow::ensure!(matches!(attachment.follow, Follow::Live), LOST);
            let routed = attachment.routed.recv().await;
            let mut views = Vec::new();
            self.read(routed, &mut views);
            self.pending.extend(views);
        }
        persistent.check(&self.pending)?;
        self.send_prompt(content, author, pinned).await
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

    /// Attaches again first after a restart the TUI has not caught up with
    /// yet, so a prompt reaches the restarted daemon.
    async fn catch_up(&mut self) {
        let mut views = self.take_views();
        views.extend(self.finish_reattach().await.unwrap_or_default());
        self.pending.extend(views);
    }

    /// Sends a prompt of `content`, on `pinned` alone if there is one, and
    /// waits until the daemon has it.
    async fn send_prompt(
        &mut self,
        content: Vec<ContentBlock>,
        author: PromptAuthor,
        pinned: Option<Arc<Link>>,
    ) -> anyhow::Result<()> {
        self.live_link()?;
        let (key, resent) = self.take_prompt_key(&content);
        let sent = self
            .requests
            .as_ref()
            .expect("attached session has requests")
            .prompt(content.clone(), author, key.clone(), pinned);
        // The requests queue sends it under one idempotency key, again
        // on the restarted daemon when this one refused it as stopping,
        // which may be after its turn already saved the prompt: the
        // daemon runs it once.
        let answer = match sent {
            Ok(answer) => self.await_answer(answer).await,
            Err(error) => Err(error),
        };
        if let Err(error) = answer {
            let of_person = author == PromptAuthor::Person;
            if of_person && (resent || may_have_saved(&error)) {
                self.unconfirmed = Some(Unconfirmed { content, key });
            }
            return Err(error);
        }
        if let Following::Attached(attachment) = &mut self.following {
            attachment.saved = true;
        }
        Ok(())
    }

    /// Waits for a prompt's `answer` while reading what the daemon sends
    /// the session meanwhile, into `pending`: the prompt may queue behind
    /// a change that waits for the session to reattach after a restart,
    /// which only reading the session's detach brings about.
    async fn await_answer<T>(
        &mut self,
        mut answer: oneshot::Receiver<anyhow::Result<T>>,
    ) -> anyhow::Result<T> {
        loop {
            let Following::Attached(attachment) = &mut self.following else {
                return answer.await.unwrap_or_else(|_| Err(anyhow::anyhow!(LOST)));
            };
            match &attachment.follow {
                Follow::Stopped(_) | Follow::Ended(_) => {
                    return answer.await.unwrap_or_else(|_| Err(anyhow::anyhow!(LOST)));
                }
                Follow::Reattaching(_) => tokio::select! {
                    biased;
                    sent = &mut answer => {
                        return sent.unwrap_or_else(|_| Err(anyhow::anyhow!(LOST)));
                    }
                    views = self.finish_reattach() => {
                        self.pending.extend(views.unwrap_or_default());
                    }
                },
                Follow::Live => tokio::select! {
                    biased;
                    sent = &mut answer => {
                        return sent.unwrap_or_else(|_| Err(anyhow::anyhow!(LOST)));
                    }
                    routed = attachment.routed.recv() => {
                        let mut views = Vec::new();
                        self.read(routed, &mut views);
                        self.pending.extend(views);
                    }
                },
            }
        }
    }

    /// The last prompt's key, if its answer never came.
    pub(in crate::tui) fn unconfirmed_key(&self) -> Option<IdempotencyKey> {
        self.unconfirmed.as_ref().map(|sent| sent.key.clone())
    }

    /// Has the same content sent again run again.
    pub(in crate::tui) fn forget_unconfirmed(&mut self) {
        self.unconfirmed = None;
    }

    /// What became of the prompt sent under `key`: nothing, when the daemon
    /// doesn't know it.
    pub(in crate::tui) async fn prompt_sent(
        &self,
        key: IdempotencyKey,
    ) -> anyhow::Result<Option<SessionPromptAnswer>> {
        let params = SessionPromptSentParams::new(self.opened_id()?, key);
        let answer = self.live_link()?.ask::<SessionPromptSent>(&params).await?;
        Ok(answer.answer)
    }

    /// The key to send `content` under, and whether it went under it before.
    /// The caller remembers it again unless the daemon has the prompt by now.
    fn take_prompt_key(&mut self, content: &[ContentBlock]) -> (IdempotencyKey, bool) {
        match self.unconfirmed.take() {
            Some(sent) if sent.content == content => (sent.key, true),
            _ => (IdempotencyKey::new(uuid::Uuid::new_v4().to_string()), false),
        }
    }
}

/// Whether the daemon may have saved a prompt that failed with `error`.
fn may_have_saved(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<DaemonFailure>()
        .is_some_and(DaemonFailure::may_have_applied)
}
