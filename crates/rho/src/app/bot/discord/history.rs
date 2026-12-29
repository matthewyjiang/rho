//! Discord history across a channel and its public threads.

use super::super::ids::{ChannelId, MessageId, ServerId};
use super::{
    api::{Api, ApiError, PAGE},
    wire::{Channel, Message},
};
use chrono::DateTime;

/// The most pages read back in one go of one channel's or thread's messages, or of a
/// channel's archived threads: 1,000 of each.
//
// 2 s for one at the 5 reads a second Discord allowed in the try, and far
// more than the 64,000 bytes a turn reads.
pub(in crate::app::bot) const PAGES: usize = 10;

impl Api {
    /// The newest message in `channel` of `server` and its threads.
    pub(in crate::app::bot) async fn newest(
        &self,
        server: ServerId,
        channel: &Channel,
    ) -> Result<MessageId, ApiError> {
        let threads = self.open_threads(server).await?;
        // A thread anyone writes in is open for an hour at least after.
        let archived = self
            .archived_threads(channel.id, /*before*/ None)
            .await?
            .threads;
        Ok(threads
            .iter()
            .chain(&archived)
            .filter(|thread| thread.thread_of() == Some(channel.id))
            .chain([channel])
            .filter_map(|place| place.last_message_id)
            .max()
            .unwrap_or(MessageId(0)))
    }
}

/// The messages in `place` after `after`, the newest [`PAGES`] pages of them.
pub(in crate::app::bot) async fn newer(
    api: &Api,
    place: ChannelId,
    after: MessageId,
) -> Result<Vec<Message>, ApiError> {
    let mut new: Vec<Message> = Vec::new();
    for _ in 0..PAGES {
        let page = api
            .messages(place, new.last().map(|message| message.id))
            .await?;
        let had = new.len();
        new.extend(page.into_iter().take_while(|message| message.id > after));
        if new.len() - had < PAGE {
            return Ok(new);
        }
    }
    tracing::warn!(channel = %place, messages = new.len(), "more was written while the bot was away than it reads back; an @ in older messages is skipped");
    Ok(new)
}
