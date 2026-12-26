//! Keeping the bot connected, and what the connection brings.

use std::{sync::Arc, time::Duration};

use rho_protocol::BotConnection;
use serde_json::Value;

use super::{
    addressed::{addresses, by_person},
    discord::{
        api::{Api, ApiError},
        gateway::{self, Ended, Event, Session},
        wire::{Channel, Guild, Message},
    },
    ids::{ChannelId, ServerId},
    record::{self, Level},
    service::{At, Bots, Live, LiveServer, Refused, State, Why},
    shown::cleaned,
};

/// The first wait before connecting again, doubled each time.
const MIN_PAUSE: Duration = Duration::from_secs(2);

/// The longest wait, and how long a connection lasts to count as one that
/// works, which starts the waits over.
//
// Either way at most 720 sign-ins a day, of the 1,000 after which Discord
// resets the token.
const MAX_PAUSE: Duration = Duration::from_secs(2 * 60);

impl Bots {
    /// Keeps the bot connected, whichever it is, and saves how far it read
    /// once `stopped`.
    pub(crate) async fn run(&self, stopped: impl std::future::Future<Output = ()>) {
        let connected = async {
            loop {
                tokio::select! {
                    () = self.0.signed_in.notified() => {}
                    () = self.stay_connected() => self.0.signed_in.notified().await,
                }
            }
        };
        tokio::select! {
            () = stopped => {}
            () = connected => {}
            () = self.expire_exchanges() => {}
        }
        self.save_noticed();
    }

    /// Connects again whenever the connection ends, until Discord refuses
    /// the bot. Returns at once without one on Discord.
    pub(super) async fn stay_connected(&self) {
        let mut session = None;
        let mut pause = MIN_PAUSE;
        loop {
            let opened = tokio::time::Instant::now();
            let ended = match self.api().await {
                Ok(api) => self.connect(&api, &mut session).await,
                Err(Refused::NoBot | Refused::NotOnDiscord | Refused::Unreadable(_)) => return,
                Err(Refused::BadToken) => Ended::Refused("its token is missing".to_owned()),
                // The credential store may need to be unlocked first.
                Err(error) => Ended::Lost(error.to_string()),
            };
            if opened.elapsed() >= MAX_PAUSE {
                pause = MIN_PAUSE;
            }
            let (why, wait) = match ended {
                Ended::Refused(why) => return self.refused(why),
                Ended::TooSoon(wait) => ("Discord asks to wait".to_owned(), wait),
                Ended::Lost(why) => {
                    let wait = pause;
                    pause = (pause * 2).min(MAX_PAUSE);
                    (why, wait)
                }
            };
            tracing::info!(%why, ?wait, "the bot is not connected to Discord, which is tried again");
            self.connection_is(BotConnection::Offline { message: why });
            tokio::time::sleep(wait).await;
        }
    }

    /// Connects until that ends. Before each new sign-in it reads who owns
    /// the app, which may have changed hands.
    async fn connect(&self, api: &Arc<Api>, session: &mut Option<Session>) -> Ended {
        if session.is_none() {
            match self.read_app(api).await {
                Ok(()) => {}
                Err(Refused::Discord(error)) => return error.into(),
                Err(Refused::BadToken) => return ApiError::BadToken.into(),
                Err(why @ Refused::Team) => return Ended::Refused(why.to_string()),
                Err(why) => return Ended::Lost(why.to_string()),
            }
        }
        tokio::select! {
            ended = gateway::run(api, session, |event| self.hear(event)) => ended,
            never = self.keep_read(api) => match never {},
        }
    }

    fn refused(&self, message: String) {
        tracing::warn!(why = %message, "the bot can't sign in; it stays offline until it is added again");
        self.connection_is(BotConnection::Refused { message });
    }

    fn connection_is(&self, connection: BotConnection) {
        {
            let mut state = self.state();
            state.live.recent = Default::default();
            state.live.connection = connection;
        }
        self.publish();
    }

    pub(super) fn hear(&self, event: Event) {
        let mut state = self.state();
        let State { record, live } = &mut *state;
        let Ok(discord) = record.discord() else {
            return;
        };
        let mut with_channels = discord.channels.values().map(|channel| channel.server.id);
        match event {
            Event::Message { channel, message } => {
                if state.hear_message(channel, message) {
                    self.save_or_warn(&state.record);
                    drop(state);
                    self.tell_changed();
                }
                return;
            }
            Event::Ready => {
                tracing::info!("the bot is connected to Discord");
                live.connection = BotConnection::Connected;
                live.recent = Default::default();
                live.refreshing = None;
                live.servers.clear();
                live.threads.clear();
                live.reading.clear();
                live.changed = with_channels.collect();
                self.tell_changed();
            }
            Event::Resumed => {
                tracing::info!("the bot is connected to Discord again");
                live.connection = BotConnection::Connected;
                live.refreshing = None;
                // One may have been looked at as the connection was lost.
                live.changed.extend(with_channels);
                self.tell_changed();
            }
            Event::Server(server) => {
                let Guild {
                    id,
                    name: Some(name),
                    ..
                } = &server
                else {
                    return;
                };
                if with_channels.any(|with| with == *id) {
                    live.changed.insert(*id);
                }
                let role = server.role_of(discord.account);
                live.servers
                    .entry(*id)
                    .and_modify(|known| {
                        known.name = cleaned(name);
                        known.role = role;
                    })
                    .or_insert_with(|| LiveServer {
                        name: cleaned(name),
                        role,
                        avatars: super::backlog::MemberAvatars::new(*id),
                    });
                live.learn(&server.threads);
            }
            Event::ServerGone(server) => {
                live.recent.forget_server(server);
                live.servers.remove(&server);
                if with_channels.any(|with| with == server) {
                    live.changed.insert(server);
                }
            }
            Event::ThreadGone(thread) => {
                live.threads.remove(&thread);
                live.recent.forget_place(thread);
            }
            Event::ServerChanged(server) => {
                live.recent.forget_server(server);
                if with_channels.any(|with| with == server) {
                    live.changed.insert(server);
                }
            }
            Event::Threads(threads) => live.learn(&threads),
        }
        drop(state);
        self.0.behind.notify_one();
        self.publish();
    }

    /// Looks at the servers that changed and reads the history of the
    /// channels that are behind, whenever there are some.
    async fn keep_read(&self, api: &Arc<Api>) -> std::convert::Infallible {
        let mut pause = MIN_PAUSE;
        loop {
            match self.catch_up(api).await {
                Ok(()) => {
                    pause = MIN_PAUSE;
                    self.0.behind.notified().await;
                }
                Err(error) => {
                    tracing::warn!(%error, ?pause, "could not read the bot's channels, which is tried again");
                    tokio::time::sleep(pause).await;
                    pause = (pause * 2).min(MAX_PAUSE);
                }
            }
        }
    }

    pub(super) async fn catch_up(&self, api: &Arc<Api>) -> Result<(), Refused> {
        loop {
            // Taken before it is asked about, so a change meanwhile counts.
            let server = {
                let mut state = self.state();
                let Some(server) = state.live.changed.pop_first() else {
                    break;
                };
                state.live.refreshing = Some(server);
                server
            };
            let result = self.look_at(api, server).await;
            let mut state = self.state();
            state.live.refreshing = None;
            if let Err(error) = result {
                state.live.changed.insert(server);
                return Err(error.into());
            }
        }
        while let Some(channel) = self.next_behind() {
            let reading = self.0.reading.lock().await;
            match self.read_history(api, channel, &reading).await {
                Err(Refused::Discord(ApiError::NotShown))
                    if !self.still_reads(api, channel).await? => {}
                read => read?,
            }
        }
        Ok(())
    }

    /// Finds out whether the bot can read `channel` at all, once Discord
    /// didn't take a request there, and notes why not. That lasts until its
    /// server changes.
    pub(super) async fn still_reads(
        &self,
        api: &Api,
        channel: ChannelId,
    ) -> Result<bool, ApiError> {
        let Some(why) = why_unreadable(api, channel).await? else {
            return Ok(true);
        };
        tracing::warn!(%channel, ?why, "the bot can't read a channel, whose @s wait until it can");
        {
            let mut state = self.state();
            let State { record, live } = &mut *state;
            // It may have been removed meanwhile.
            if record
                .discord()
                .is_ok_and(|discord| discord.channels.contains_key(&channel))
            {
                live.recent.forget_place(channel);
                live.unreadable.insert(channel, why);
            }
        }
        self.publish();
        Ok(false)
    }

    fn next_behind(&self) -> Option<ChannelId> {
        let state = self.state();
        let discord = state.record.discord().ok()?;
        let live = &state.live;
        // The bot's role is known with its server, and may be what is @ed.
        let is_behind = |(id, channel): &(&ChannelId, &record::Channel)| {
            live.can_read(**id)
                && live.servers.contains_key(&channel.server.id)
                && live
                    .reading
                    .get(id)
                    .is_none_or(|reading| reading.heard.is_some())
        };
        discord.channels.iter().find(is_behind).map(|(id, _)| *id)
    }

    /// Notes which of the added channels on `server` the bot still sees, and
    /// their names.
    async fn look_at(&self, api: &Api, server: ServerId) -> Result<(), ApiError> {
        let seen = match api.channels(server).await {
            Err(ApiError::NotShown) => Vec::new(),
            seen => seen?,
        };
        let mut state = self.state();
        let State { record, live } = &mut *state;
        let Ok(discord) = record.discord_mut() else {
            return Ok(());
        };
        let mut renamed = false;
        for (id, channel) in &mut discord.channels {
            if channel.server.id != server {
                continue;
            }
            let Some(now) = seen.iter().find(|seen| seen.id == *id) else {
                live.recent.forget_place(*id);
                live.unreadable.insert(*id, Why::Missing);
                live.reading.remove(id);
                continue;
            };
            live.unwritable.remove(id);
            // Tried again, as it may be readable now.
            if live.unreadable.remove(id).is_some() {
                self.tell_changed();
            }
            let server_name = live.servers.get(&server).map(|server| server.name.clone());
            let names = (
                cleaned(now.name.as_deref().unwrap_or_default()),
                server_name.unwrap_or_else(|| channel.server.name.clone()),
            );
            if names != (channel.name.clone(), channel.server.name.clone()) {
                (channel.name, channel.server.name) = names;
                renamed = true;
            }
        }
        if renamed {
            self.save_or_warn(record);
        }
        drop(state);
        self.publish();
        Ok(())
    }
}

async fn why_unreadable(api: &Api, channel: ChannelId) -> Result<Option<Why>, ApiError> {
    match api.channel(channel).await {
        Err(ApiError::NotShown) => return Ok(Some(Why::Missing)),
        seen => drop(seen?),
    }
    match api.archived_threads(channel, /*before*/ None).await {
        Err(ApiError::NotShown) => Ok(Some(Why::NoHistory)),
        read => read.map(|_| None),
    }
}

impl State {
    /// A message came in `at`, a channel or a thread. Of one nobody added,
    /// nothing else is read. Returns whether it changed what a turn goes by,
    /// as an @ that now waits.
    fn hear_message(&mut self, at: ChannelId, message: Value) -> bool {
        let (channel, thread) = match self.live.threads.get(&at) {
            Some(of) => (*of, Some(at)),
            None => (at, None),
        };
        let is_added = |discord: &record::Discord| discord.channels.contains_key(&channel);
        if !self.record.discord().is_ok_and(is_added) {
            return false;
        }
        let Ok(message) = serde_json::from_value::<Message>(message) else {
            tracing::warn!(%channel, "Discord sent a message Rho can't read");
            return false;
        };
        let at = self.at(channel, thread, &message);
        let State { record, live } = &mut *self;
        let Ok(discord) = record.discord_mut() else {
            return false;
        };
        if let Some(added) = discord.channels.get(&channel) {
            if let Some(server) = live.servers.get_mut(&added.server.id) {
                server.avatars.remember(&message);
            }
        }
        let changed = by_person(&message) && discord.person_wrote(channel);
        // Until its history is asked for, that will have this one too.
        let Some(reading) = live.reading.get_mut(&channel) else {
            return changed;
        };
        match (&mut reading.heard, at) {
            (Some(heard), Some(at)) => {
                match heard.iter_mut().find(|earlier| at.replaces(earlier)) {
                    Some(earlier) => *earlier = at,
                    None => heard.push(at),
                }
            }
            (Some(_), None) => {}
            (None, Some(at)) if !reading.read.contains(&at.message) => {
                let source = if live.can_read(channel) && thread.is_none() {
                    discord.capture(channel, &message)
                } else {
                    None
                };
                let noticed = discord.notice(channel, &at);
                if let Some(ask) = discord.channels.get_mut(&channel).and_then(|added| {
                    added
                        .waiting
                        .iter_mut()
                        .find(|ask| ask.message == at.message)
                }) {
                    ask.live = source;
                }
                return noticed || changed;
            }
            (None, _) => discord.noticed(channel, message.id),
        }
        changed
    }

    /// The @ that `message`, in `channel` or its `thread`, is; `None` if it
    /// is none, or of an account with no level there.
    pub(super) fn at(
        &self,
        channel: ChannelId,
        thread: Option<ChannelId>,
        message: &Message,
    ) -> Option<At> {
        let discord = self.record.discord().ok()?;
        let server = self
            .live
            .servers
            .get(&discord.channels.get(&channel)?.server.id);
        let role = server.and_then(|server| server.role);
        let asker = message.author.id;
        let counts = addresses(message, discord.account, role)
            && discord.level(channel, asker) > Level::None;
        counts.then_some(At {
            message: message.id,
            thread,
            asker,
        })
    }
}

impl Live {
    /// Keeps which channel each public thread in `threads` is of.
    pub(super) fn learn(&mut self, threads: &[Channel]) {
        let public = threads
            .iter()
            .filter_map(|thread| Some((thread.id, thread.thread_of()?)));
        self.threads.extend(public);
    }
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod tests;
