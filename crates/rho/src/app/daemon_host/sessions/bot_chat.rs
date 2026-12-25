//! The private chat of the machine's bot (see `crate::app::bot`): one
//! lasting session, in the bot's own folder. It has the tools, the model and
//! the rights of any session of the person, and what the bot sends there
//! with `message_channel` is what they are shown.

use rho_protocol::{self as wire, RpcError};

use super::{super::wire::session_to_wire, Sessions};
use crate::{hooks::Presence, paths::BotPlace};

impl Sessions {
    /// The session of the bot's private chat, loaded: the one it has, or a
    /// new one, if there is none yet or it was deleted.
    pub(in crate::app::daemon_host) async fn open_bot_chat(
        &self,
    ) -> Result<wire::SessionId, RpcError> {
        let bot = self.bot()?;
        let session = self
            .bot_session(bot, BotPlace::Chat, Presence::PersonThere)
            .await?;
        self.reload_chat_hooks(&session).await;
        self.name_bot_chat().await;
        Ok(session_to_wire(session.id.clone()))
    }

    /// Names the bot's chat, if there is one, as the bot is called.
    pub(in crate::app::daemon_host) async fn name_bot_chat(&self) {
        let Some(bot) = &self.bot else {
            return;
        };
        if let Ok(Some(chat)) = bot.chat() {
            self.name_bot_session(bot, BotPlace::Chat, wire::SessionId::new(chat))
                .await;
        }
    }
}

#[cfg(test)]
#[path = "bot_chat_tests.rs"]
mod tests;
