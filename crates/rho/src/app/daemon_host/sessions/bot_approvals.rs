//! Shows the person what waits for their yes (see `app::bot`): each question
//! is open, as a request of its own, in the private chat, wherever it came
//! up, for as long as the bot's record has it. So the chat is opened for one,
//! also after a restart.

use std::{sync::Arc, time::Duration};

use rho_protocol::{
    display::{
        NotificationCard, NotificationDelivery, NotificationOutcome, NotificationPreview,
        NotificationSubject, NotificationTone, NotificationVisibility,
    },
    InputRequestId, RpcError,
};

use super::{
    engine::Engine,
    inputs::{self, Answered},
    LoadedSession, Sessions,
};
use crate::{
    app::{
        bot::{self, BotSession, Bots, Ended},
        session_events::card,
    },
    display_transcript::{DisplayRow, NotificationRow},
    hooks::Presence,
    paths::BotPlace,
};

/// The wait before the next look while something is open: the chat may not
/// have opened, or a delete that failed took it out of the daemon.
const PAUSE: Duration = Duration::from_secs(60);

impl Sessions {
    /// Keeps open just what waits, until the daemon starts stopping.
    pub(super) async fn show_bot_approvals(&self, bot: &Bots) {
        loop {
            // Before the look, so no change after it is missed.
            let changed = bot.changed();
            tokio::pin!(changed);
            self.show_bot_approvals_now(bot).await;
            tokio::select! {
                () = self.stopping.cancelled() => return,
                () = changed => {}
                () = tokio::time::sleep(PAUSE), if !bot.open_approvals().is_empty() => {}
            }
        }
    }

    async fn show_bot_approvals_now(&self, bot: &Bots) {
        let is_chat = |session: &Arc<LoadedSession>| matches!(&session.bot, Some(bot @ BotSession::Chat(_)) if bot.is_current());
        if !bot.open_approvals().is_empty() && !self.loaded().values().any(is_chat) {
            // The person sees a question that waits once they open the chat,
            // if it can't open without them.
            let opened = self.bot_session(bot, BotPlace::Chat, Presence::NobodyThere);
            if let Err(error) = opened.await {
                tracing::warn!(%error, "could not open the private chat, where the bot asks something");
            }
        }
        let loaded: Vec<_> = self.loaded().values().cloned().collect();
        for session in loaded.iter().filter(|session| session.bot.is_some()) {
            let asks_here = is_chat(session);
            let gone = session.change_inputs(|inputs| {
                // Read under the requests' lock, as an answer settles.
                inputs.show_bot_approvals(match asks_here {
                    true => bot.open_approvals(),
                    false => Vec::new(),
                })
            });
            // They go on in the chat that took its place.
            if asks_here {
                for approval in gone {
                    session.leave_line(bot::ended_line(&approval, Ended::Closed));
                }
            }
        }
    }

    /// The person answered `answered`, which was request `id` in `session`.
    /// Only an answer that counted says so in the chat.
    pub(super) fn settle_bot_approval(
        &self,
        session: &Arc<LoadedSession>,
        id: InputRequestId,
        answered: Answered,
    ) -> Result<(), RpcError> {
        let Answered {
            question,
            approval,
            ended,
        } = answered;
        let bot = self.bot.as_ref().ok_or_else(|| inputs::not_open(id))?;
        // One that could not be saved is asked again.
        let waited = bot
            .settle(&question)
            .map_err(|error| inputs::invalid(error.to_string()))?;
        let ended = if waited { ended } else { Ended::Closed };
        session.leave_line(bot::ended_line(&approval, ended));
        if waited {
            Ok(())
        } else {
            Err(inputs::not_open(id))
        }
    }
}

impl LoadedSession {
    /// Has `line` stay in the conversation, for the person alone: after the
    /// turn under way, which its row must not cut in two.
    fn leave_line(self: &Arc<Self>, line: String) {
        let session = Arc::clone(self);
        tokio::spawn(async move {
            let mut engine = session.engine.lock().await;
            let runtime = engine.as_mut().and_then(Engine::as_rho_mut);
            let Some(runtime) = runtime else {
                return;
            };
            let row = NotificationRow::single(
                NotificationCard {
                    title: line,
                    sender: "Rho".to_owned(),
                    recipient: "you".to_owned(),
                    delivery: NotificationDelivery::Received,
                    tone: NotificationTone::Neutral,
                    preview: NotificationPreview::default(),
                    visibility: NotificationVisibility::Conversation,
                    reference: None,
                    subtitle: None,
                    body: String::new(),
                    output: None,
                    details: Vec::new(),
                },
                NotificationSubject::BotApproval {
                    session: None,
                    machine: None,
                },
                NotificationOutcome::Completed,
            );
            let row = DisplayRow::Notification(Box::new(row));
            if let Err(error) = runtime.save_row(row.clone()) {
                tracing::warn!(session = %session.id, %error, "could not save how a question of the bot ended");
            }
            session.feed.publish([card(&row)]);
        });
    }

    /// Whether the bot asks something in it, which nobody could answer once
    /// it is unloaded.
    pub(super) fn has_bot_approvals(&self) -> bool {
        self.inputs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .has_bot_approvals()
    }
}

#[cfg(test)]
#[path = "bot_approvals_tests.rs"]
mod tests;
