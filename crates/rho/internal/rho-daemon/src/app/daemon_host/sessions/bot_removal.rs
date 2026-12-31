//! Deletes what was removed of the machine's bot (see
//! `rho_bot::removal`): its token, its conversations, each as any
//! session is deleted, and then its folder. Each step finds done what an
//! earlier try did, so one that fails or is cut short is tried again whole.

use std::time::Duration;

use rho_protocol::{DeleteWork, ErrorCode, RpcError, SessionDeleteParams};
use rho_sdk::SessionId;

use super::{super::wire::session_to_wire, Sessions};
use rho_bot::{Bots, Part, Refused, Removal};
use rho_sessions::session::clearing;

/// The wait before what could not be deleted is tried again: it waits for a
/// person, who closes a conversation or unlocks the credential store.
const PAUSE: Duration = Duration::from_secs(60);

/// After how long it says that a removal is still under way.
//
// One of three conversations took 0.1 s.
const LONG: Duration = Duration::from_secs(5);

impl Sessions {
    /// Removes `part` of the bot, and returns once all of it is deleted.
    pub(in crate::app::daemon_host) async fn remove_of_bot(
        &self,
        bot: &Bots,
        part: Part,
    ) -> Result<(), RpcError> {
        bot.begin_removal(part).await?;
        Ok(self.finish_removal(bot).await?)
    }

    /// Finishes the removals that failed, or that an earlier daemon or a
    /// client that left began, until the daemon starts stopping.
    pub(super) async fn finish_removals(&self, bot: &Bots) {
        loop {
            // Before the look, so no removal after it is missed.
            let changed = bot.changed();
            tokio::pin!(changed);
            if let Err(error) = self.finish_removal(bot).await {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::bot_removal", %error, "the bot is not all deleted yet");
            }
            let waits = bot.removal().is_some();
            tokio::select! {
                () = self.stopping.cancelled() => return,
                () = changed, if !waits => {}
                () = tokio::time::sleep(PAUSE), if waits => {}
            }
        }
    }

    async fn finish_removal(&self, bot: &Bots) -> Result<(), Refused> {
        let _removing = bot.removing().await;
        let Some(removal) = bot.removal() else {
            return Ok(());
        };
        let deleting = self.delete_removed(bot, &removal);
        tokio::pin!(deleting);
        let deleted = match tokio::time::timeout(LONG, &mut deleting).await {
            Ok(deleted) => deleted,
            Err(_) => {
                bot.removal_waits(
                    "your credential store may ask to be unlocked, or a turn doesn't end",
                );
                deleting.await
            }
        };
        bot.end_removal(deleted)
    }

    async fn delete_removed(&self, bot: &Bots, removal: &Removal) -> Result<(), String> {
        // Beside each other, as the credential store may wait for someone to
        // unlock it.
        let (token, rest) = tokio::join!(self.unless_stopping(bot.delete_token(removal)), async {
            let rest = self.delete_all_but_token(bot, removal).await;
            // At once, as the token may take long.
            rest.inspect_err(|why| bot.removal_failed(why))
        });
        match (token.ok_or("Rho is stopping")?, rest) {
            (Err(token), Err(rest)) => Err(format!("{token}; {rest}")),
            (token, rest) => token.and(rest),
        }
    }

    async fn delete_all_but_token(&self, bot: &Bots, removal: &Removal) -> Result<(), String> {
        let mut deleted = Ok(());
        for session in removal.sessions() {
            // One that is held keeps no other.
            deleted = deleted.and(self.delete_talk(session).await);
        }
        // Then nothing writes there any more.
        deleted?;
        bot.delete_folders(removal).await?;
        if removal.whole {
            let wanted = self.clear_words_soon().await;
            wanted.map_err(|error| format!("its words in the search index: {error:#}"))?;
        }
        Ok(())
    }

    /// Deletes the bot's conversation `session`, and stops what it does.
    async fn delete_talk(&self, session: &str) -> Result<(), String> {
        let Ok(id) = SessionId::from_string(session) else {
            return Ok(());
        };
        let params = SessionDeleteParams {
            session: session_to_wire(id.clone()),
            unless_attached: false,
            work: DeleteWork::Stop,
        };
        match self.delete(params).await {
            Ok(_) => Ok(()),
            // Nothing of it is saved but what someone left unsent there.
            Err(error) if error.error_code() == Some(ErrorCode::SessionNotFound) => {
                self.try_forget_session(&id)
                    .map_err(|error| format!("conversation {session}: {error}"))?;
                self.on_store(move |root| clearing::clear_drafts(root, id.as_str()))
                    .await
                    .map_err(|error| format!("conversation {session}: {error:#}"))
            }
            Err(error) => Err(format!("conversation {session}: {}", error.message)),
        }
    }
}

#[cfg(test)]
#[path = "bot_removal_tests.rs"]
mod tests;
