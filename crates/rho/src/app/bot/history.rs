//! Reading what no connection brought: the messages written while Rho was
//! off or its session lost, from the channel's history and its threads'.

use chrono::DateTime;
use rho_protocol::BotConnection;
use tokio::sync::MutexGuard;

use super::{
    addressed::by_person,
    discord::{
        api::{Api, ApiError, PAGE},
        wire::{Channel, Message},
    },
    ids::{ChannelId, MessageId, ServerId},
    service::{Bots, Refused, State},
};

/// The most pages read back in one go of one channel's or thread's messages, or of a
/// channel's archived threads: 1,000 of each.
//
// 2 s for one at the 5 reads a second Discord allowed in the try, and far
// more than the 64,000 bytes a turn reads.
pub(super) const PAGES: usize = 10;

/// The first message of Unix time 0 for Discord, 2015, in milliseconds.
const EPOCH_MS: u64 = 1_420_070_400_000;

impl MessageId {
    /// When it was written, in Unix milliseconds.
    pub(super) fn at_ms(self) -> i64 {
        i64::try_from((self.0 >> 22) + EPOCH_MS).unwrap_or(i64::MAX)
    }
}

impl Bots {
    /// The newest message in `channel` of `server` and its threads.
    pub(super) async fn newest(
        &self,
        api: &Api,
        server: ServerId,
        channel: &Channel,
    ) -> Result<MessageId, ApiError> {
        let threads = api.open_threads(server).await?;
        // A thread anyone writes in is open for an hour at least after.
        let archived = api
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

    /// Reads every message of `channel` since the last one noticed, and
    /// keeps the @s among them. An edited one counts as it stands: nothing
    /// says whether the @ was there before, and silence would be worse.
    /// `_reading` is [`super::service::Shared::reading`]'s.
    pub(super) async fn read_history(
        &self,
        api: &Api,
        channel: ChannelId,
        _reading: &MutexGuard<'_, ()>,
    ) -> Result<(), Refused> {
        let (server, from) = {
            let mut state = self.state();
            let State { record, live } = &mut *state;
            let discord = record.discord()?;
            let added = discord.channels.get(&channel).ok_or(Refused::NotAdded)?;
            // What comes meanwhile is only heard while connected, and which
            // role there is the bot's comes with the server.
            let is_known = live.servers.contains_key(&added.server.id);
            if !is_known || !live.is_connected() {
                return Err(Refused::NotConnected);
            }
            let reading = live.reading.entry(channel).or_default();
            reading.heard.get_or_insert_default();
            (added.server.id, added.noticed)
        };
        let mut found = Vec::new();
        for (place, thread) in self.places(api, server, channel, from).await? {
            let new = match newer(api, place, from).await {
                // It was deleted meanwhile.
                Err(ApiError::NotShown) if thread.is_some() => continue,
                new => new?,
            };
            found.extend(new.into_iter().map(|message| (thread, message)));
        }
        found.sort_by_key(|(_, message)| message.id);
        self.take_history(channel, &found)
    }

    /// Notices the @s in `found`, the history of `channel` in order, and
    /// those the connection brought meanwhile. Refuses when the
    /// connection was lost since: what came then may be in neither.
    fn take_history(
        &self,
        channel: ChannelId,
        found: &[(Option<ChannelId>, Message)],
    ) -> Result<(), Refused> {
        let mut state = self.state();
        let ats: Vec<_> = found
            .iter()
            .filter_map(|(thread, message)| state.at(channel, *thread, message))
            .collect();
        let State { record, live } = &mut *state;
        let discord = record.discord_mut()?;
        let reading = live
            .reading
            .get_mut(&channel)
            .filter(|_| live.connection == BotConnection::Connected)
            .ok_or(Refused::NotConnected)?;
        // Also those that don't count: one may be of someone with a level by
        // the time the connection brings it.
        let read = found.iter().map(|(_, message)| message.id);
        reading.read.extend(read);
        let mut asked = false;
        if found.iter().any(|(_, message)| by_person(message)) {
            discord.person_wrote(channel);
        }
        let mut heard = reading.heard.take().unwrap_or_default();
        for at in &ats {
            let source = heard
                .iter_mut()
                .find(|(event, _)| event.message == at.message)
                .and_then(|(_, source)| source.take());
            asked |= discord.notice(channel, at, source);
        }
        for (at, source) in heard {
            if source.is_some() || !reading.read.contains(&at.message) {
                asked |= discord.notice(channel, &at, source);
            }
        }
        if let Some((_, last)) = found.last() {
            discord.noticed(channel, last.id);
        }
        if !found.is_empty() || asked {
            self.save_or_warn(record);
        }
        drop(state);
        if asked {
            self.tell_changed();
        }
        Ok(())
    }

    /// `channel`, and each public thread of it with a message newer than
    /// `from`, with which thread it is.
    async fn places(
        &self,
        api: &Api,
        server: ServerId,
        channel: ChannelId,
        from: MessageId,
    ) -> Result<Vec<(ChannelId, Option<ChannelId>)>, ApiError> {
        let mut threads = api.open_threads(server).await?;
        let mut before: Option<String> = None;
        for page in 1.. {
            let archived = api.archived_threads(channel, before.as_deref()).await?;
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
        self.state().live.learn(&threads);
        let is_new = |thread: &&Channel| thread.last_message_id.is_some_and(|last| last > from);
        let new = threads.iter().filter(is_new);
        let mut places = vec![(channel, None)];
        places.extend(new.map(|thread| (thread.id, Some(thread.id))));
        Ok(places)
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

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
