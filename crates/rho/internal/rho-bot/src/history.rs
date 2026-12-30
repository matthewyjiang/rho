//! Reading what no connection brought: the messages written while Rho was
//! off or its session lost, from the channel's history and its threads'.

use rho_gateways::discord::ids::ChannelId;
use rho_gateways::discord::{addressed::by_person, api::Api, wire::Message};
use rho_protocol::BotConnection;
use tokio::sync::MutexGuard;

use super::service::{Bots, Refused, State};

impl Bots {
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
        let threads = api.public_threads(server, channel, from).await?;
        self.state().live.threads.learn(&threads);
        let found = api.since(channel, &threads, from).await?;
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
        let newest = reading.replay.remember(found);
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
            if source.is_some() || !reading.replay.includes(at.message) {
                asked |= discord.notice(channel, &at, source);
            }
        }
        if let Some(last) = newest {
            discord.noticed(channel, last);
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
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
