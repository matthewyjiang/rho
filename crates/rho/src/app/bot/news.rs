//! What each of the bot's conversations is told of the others: in the Rho
//! chat, how many messages people wrote in a channel, as the channel's turns
//! read them, and in a channel, that the Rho chat went on. Only the owner's own
//! message brings such a line, which stays in the conversation with it. What to
//! make of one is in the prompts.

use rho_protocol::MessageId;
use rho_sdk::SessionId;
use serde::{Deserialize, Serialize};

use super::{
    ids::{ChannelId, MessageId as DiscordId},
    service::Bots,
};
use crate::app::prompt_content::PromptContext;

/// What an @ of the owner is told first once he wrote in the Rho chat.
pub(super) const CHAT_MOVED: &str =
    "[Rho] There is something new in your Rho chat since your owner last asked here.";

/// What a channel's session read since the owner last wrote in the Rho chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Unread {
    /// The session's message that brought the first of it.
    from: MessageId,
    /// How many messages others wrote on Discord.
    messages: usize,
}

/// What a turn that answers an @ gives its session.
pub(crate) struct Brings {
    /// Where it read, and up to which message.
    pub(super) place: ChannelId,
    pub(super) read: DiscordId,
    /// How many messages others wrote there.
    pub(super) messages: usize,
    /// Whether it says that the Rho chat went on.
    pub(super) chat_moved: bool,
}

impl Bots {
    /// `session` has what a turn in `channel` `brings`, in its message `from`.
    /// Rho may end before the turn does, and tells none of it again.
    pub(crate) fn brought(
        &self,
        channel: ChannelId,
        session: &SessionId,
        from: MessageId,
        brings: &Brings,
    ) {
        self.change_channel(channel, |channel| {
            let talk = channel.talk.as_mut();
            if let Some(talk) = talk.filter(|talk| talk.session == session.as_str()) {
                let unread = talk.unread.get_or_insert(Unread { from, messages: 0 });
                unread.messages += brings.messages;
                talk.has_read(brings.place, brings.read);
                // One that didn't say so leaves it to the next. After one that
                // did, the session looks the chat up later than this, so finds
                // what the owner wrote there meanwhile too.
                talk.chat_moved &= !brings.chat_moved;
            }
        });
    }

    /// The owner writes in the Rho chat, which `chat` is: a line for each
    /// channel with something new, told once.
    pub(super) fn chat_news(&self, chat: &SessionId) -> PromptContext {
        let told = self.change(|record, _| {
            let bot = record.bot.as_mut();
            let bot = bot.filter(|bot| bot.chat.as_deref() == Some(chat.as_str()));
            let discord = bot.and_then(|bot| bot.discord.as_mut());
            let mut lines = Vec::new();
            for channel in discord.into_iter().flat_map(|on| on.channels.values_mut()) {
                let Some(talk) = &mut channel.talk else {
                    continue;
                };
                talk.chat_moved = true;
                if let Some(Unread { from, messages }) = talk.unread.take() {
                    let plural = if messages == 1 { "" } else { "s" };
                    // Enough of it for `sessions`; the prompt names the session.
                    let id = from.as_str();
                    let from = id.get(id.len().saturating_sub(8)..).unwrap_or(id);
                    lines.push(format!(
                        "[Rho] {messages} new message{plural} in {} since you last talked here, from {from}",
                        // Whoever runs the server names it.
                        serde_json::json!(format!("#{}", channel.name)),
                    ));
                }
            }
            Ok(lines)
        });
        let lines = told.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not save what the Rho chat is told of the channels");
            Vec::new()
        });
        let blocks = lines.into_iter().map(PromptContext::of);
        blocks
            .reduce(|all, next| next.after(all))
            .unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "news_tests.rs"]
mod tests;
