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
const PAGES: usize = 10;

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

    /// Include quiet threads: a live message can arrive before the history does.
    pub(in crate::app::bot) async fn public_threads(
        &self,
        server: ServerId,
        channel: ChannelId,
        from: MessageId,
    ) -> Result<Vec<Channel>, ApiError> {
        let mut threads = self.open_threads(server).await?;
        let mut before: Option<String> = None;
        for page in 1.. {
            let archived = self.archived_threads(channel, before.as_deref()).await?;
            let oldest = archived
                .threads
                .last()
                .and_then(|thread| thread.thread_metadata.clone());
            threads.extend(archived.threads);
            // One archived before `from` has nothing newer.
            let Some(oldest) = oldest
                .map(|oldest| oldest.archive_timestamp)
                .filter(|_| archived.has_more)
                .filter(|at| {
                    DateTime::parse_from_rfc3339(at)
                        .is_ok_and(|at| at.timestamp_millis() >= from.at_ms())
                })
            else {
                break;
            };
            if page == PAGES {
                tracing::warn!(%channel, threads = PAGES * PAGE, "more threads were archived while the bot was away than it looks through; an @ in the others is skipped");
                break;
            }
            before = Some(oldest);
        }
        threads.retain(|thread| thread.thread_of() == Some(channel));
        Ok(threads)
    }

    pub(in crate::app::bot) async fn since(
        &self,
        channel: ChannelId,
        threads: &[Channel],
        from: MessageId,
    ) -> Result<Vec<(Option<ChannelId>, Message)>, ApiError> {
        let active = threads
            .iter()
            .filter(|thread| thread.last_message_id.is_some_and(|last| last > from));
        let places = std::iter::once(None).chain(active.map(|thread| Some(thread.id)));
        let mut found = Vec::new();
        for thread in places {
            let place = thread.unwrap_or(channel);
            let new = match newer(self, place, from).await {
                // It was deleted meanwhile.
                Err(ApiError::NotShown) if thread.is_some() => continue,
                new => new?,
            };
            found.extend(new.into_iter().map(|message| (thread, message)));
        }
        found.sort_by_key(|(_, message)| message.id);
        Ok(found)
    }

    pub(in crate::app::bot) async fn check_history(
        &self,
        channel: ChannelId,
    ) -> Result<(), ApiError> {
        self.archived_threads(channel, /*before*/ None)
            .await
            .map(drop)
    }
}

/// The messages in `place` after `after`, the newest [`PAGES`] pages of them.
async fn newer(api: &Api, place: ChannelId, after: MessageId) -> Result<Vec<Message>, ApiError> {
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

/// All messages already recovered from history, even those whose author
/// only gained permission after the read but before live delivery.
#[derive(Default)]
pub(in crate::app::bot) struct Replay(std::collections::HashSet<MessageId>);

impl Replay {
    pub(in crate::app::bot) fn remember(
        &mut self,
        found: &[(Option<ChannelId>, Message)],
    ) -> Option<MessageId> {
        self.0.extend(found.iter().map(|(_, message)| message.id));
        found.last().map(|(_, message)| message.id)
    }

    pub(in crate::app::bot) fn includes(&self, id: MessageId) -> bool {
        self.0.contains(&id)
    }
}

pub(in crate::app::bot) const HISTORY_LIMIT: usize = PAGES * PAGE;

/// A turn stops as soon as its context is full. Don't request another
/// page until the caller asks for another message.
pub(in crate::app::bot) struct Window {
    place: ChannelId,
    after: MessageId,
    before: MessageId,
    page: std::vec::IntoIter<Message>,
    pages: usize,
    more: bool,
}

impl Window {
    pub(in crate::app::bot) fn new(
        place: ChannelId,
        after: Option<MessageId>,
        ask: MessageId,
    ) -> Self {
        Self {
            place,
            after: after.unwrap_or(MessageId(0)),
            before: ask,
            page: Default::default(),
            pages: 0,
            more: true,
        }
    }

    pub(in crate::app::bot) async fn next(
        &mut self,
        api: &Api,
    ) -> Result<Option<Message>, ApiError> {
        loop {
            if let Some(message) = self.page.next() {
                if message.id <= self.after {
                    self.more = false;
                    self.page = Default::default();
                    return Ok(None);
                }
                self.before = message.id;
                if !message.is_notice() {
                    return Ok(Some(message));
                }
            } else if self.more && self.pages < PAGES {
                let page = api.messages(self.place, Some(self.before)).await?;
                self.more = page.len() >= PAGE;
                self.page = page.into_iter();
                self.pages += 1;
            } else {
                return Ok(None);
            }
        }
    }

    /// A full final page counts as truncated even if it ended with notices.
    pub(in crate::app::bot) fn truncated(&self) -> bool {
        self.pages == PAGES && self.more
    }
}

impl Message {
    pub(in crate::app::bot) fn is_notice(&self) -> bool {
        self.content.is_empty() && self.attachments.is_empty()
    }
}

impl Api {
    /// A thread started from a message shares its ID, but the message
    /// itself is in the parent channel. Other threads have no starter there.
    pub(in crate::app::bot) async fn thread_starter(
        &self,
        channel: ChannelId,
        thread: ChannelId,
    ) -> Result<Option<Message>, ApiError> {
        match self.message(channel, MessageId(thread.0)).await {
            Err(ApiError::NotShown) => Ok(None),
            message => message.map(Some),
        }
    }
}
