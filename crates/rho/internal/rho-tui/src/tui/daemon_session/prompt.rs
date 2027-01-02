//! Sending the session a prompt, so that the daemon runs it once: also when
//! its answer never comes and the person sends it again.

use crate::tui::daemon_failure::ask_on;
use std::sync::Arc;

use rho_protocol::{
    methods::SessionPromptSent, ContentBlock, IdempotencyKey, PromptAuthor, SessionPromptResponse,
    SessionPromptSentParams,
};
use tokio::sync::oneshot;

use super::{follow::Follow, DaemonSession, Following, LOST, NOT_OPENED};
use crate::tui::{
    daemon_failure::DaemonFailure, during_turn::Delivery, persistent_command::PromptMode,
};
use rho_daemon_link::daemon_client::Link;

/// Why a prompt was not sent, as far as this terminal knows.
#[derive(Debug)]
pub(in crate::tui) struct PromptNotSent {
    pub(in crate::tui) error: anyhow::Error,
    /// The key of a person's prompt the daemon may have all the same, as when
    /// it was killed before it answered: asked by it, a daemon says what
    /// became of the prompt ([`DaemonSession::prompt_sent`]).
    pub(in crate::tui) unanswered: Option<IdempotencyKey>,
}

impl From<anyhow::Error> for PromptNotSent {
    fn from(error: anyhow::Error) -> Self {
        Self {
            error,
            unanswered: None,
        }
    }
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
    ) -> Result<(), PromptNotSent> {
        let pinned = self.ready_for_prompt(persistent).await?;
        self.send_prompt(content, author, Delivery::AfterTurn, pinned)
            .await
    }

    /// Waits until a prompt may be sent; returns the connection it has to go
    /// on, if it is to be that one alone.
    async fn ready_for_prompt(
        &mut self,
        persistent: PromptMode,
    ) -> anyhow::Result<Option<Arc<Link>>> {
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
        Ok(pinned)
    }

    /// Sends `content` for the turn under way or the one after it, as
    /// `delivery` says: it waits in the daemon until then, and starts a turn
    /// at once if that just ended.
    /// Otherwise as [`Self::prompt`], but the session's persistent reasoning
    /// is whatever it is once the message runs.
    pub(in crate::tui) async fn queue_message(
        &mut self,
        content: Vec<ContentBlock>,
        delivery: Delivery,
    ) -> Result<(), PromptNotSent> {
        self.catch_up().await;
        self.send_prompt(
            content,
            PromptAuthor::Person,
            delivery,
            /*pinned*/ None,
        )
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
        delivery: Delivery,
        pinned: Option<Arc<Link>>,
    ) -> Result<(), PromptNotSent> {
        self.live_link()?;
        let key = IdempotencyKey::new(uuid::Uuid::new_v4().to_string());
        // The requests queue sends it under one idempotency key, again
        // on the restarted daemon when this one refused it as stopping,
        // which may be after its turn already saved the prompt: the
        // daemon runs it once.
        let answer = self
            .requests
            .as_ref()
            .expect("attached session has requests")
            .prompt(content, author, delivery, key.clone(), pinned)?;
        if let Err(error) = self.await_answer(answer).await {
            let may_have_it = author == PromptAuthor::Person && may_have_saved(&error);
            return Err(PromptNotSent {
                error,
                unanswered: may_have_it.then_some(key),
            });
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

    /// What became of the prompt sent under `key`: nothing, when the daemon
    /// doesn't know it.
    pub(in crate::tui) async fn prompt_sent(
        &self,
        key: IdempotencyKey,
    ) -> anyhow::Result<Option<SessionPromptResponse>> {
        let params = SessionPromptSentParams::new(self.opened_id()?, key);
        let answer = ask_on::<SessionPromptSent>(self.live_link()?.as_ref(), &params).await?;
        Ok(answer.answer)
    }
}

/// Whether the daemon may have saved a prompt that failed with `error`.
fn may_have_saved(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<DaemonFailure>()
        .is_some_and(DaemonFailure::may_have_applied)
}
