//! What the daemon keeps of the bot: its channels, what each account may do
//! in them, and the @s no turn took yet. No one's messages are in it.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use rho_protocol::BotLevel;
use serde::{Deserialize, Serialize};

use super::{
    ids::{AccountId, ApplicationId, ChannelId, MessageId, ServerId},
    service::{At, Refused},
};

/// What an account may do in a channel, each level more than the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Level {
    /// The bot ignores it.
    None,
    /// It gets answers.
    Ask,
    /// It gets answers, and may ask for work, which a person approves.
    Work,
}

impl From<Level> for BotLevel {
    fn from(level: Level) -> Self {
        match level {
            Level::None => Self::None,
            Level::Ask => Self::Ask,
            Level::Work => Self::Work,
        }
    }
}

/// The state file's content.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Record {
    pub(super) bot: Option<Bot>,
}

impl Record {
    /// The bot on Discord, for all that needs it there.
    pub(super) fn discord(&self) -> Result<&Discord, Refused> {
        let bot = self.bot.as_ref().ok_or(Refused::NoBot)?;
        bot.discord.as_ref().ok_or(Refused::NotOnDiscord)
    }

    /// [`Self::discord`], to change it.
    pub(super) fn discord_mut(&mut self) -> Result<&mut Discord, Refused> {
        let bot = self.bot.as_mut().ok_or(Refused::NoBot)?;
        bot.discord.as_mut().ok_or(Refused::NotOnDiscord)
    }
}

/// The machine's bot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Bot {
    pub(super) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) discord: Option<Discord>,
}

/// The bot on Discord.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Discord {
    pub(super) application: ApplicationId,
    pub(super) account: AccountId,
    pub(super) owner: Owner,
    pub(super) channels: BTreeMap<ChannelId, Channel>,
}

/// Who owns the app, and so decides over the bot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Owner {
    pub(super) id: AccountId,
    pub(super) name: String,
}

/// A Discord server, by its id and the name it last had.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Server {
    pub(super) id: ServerId,
    pub(super) name: String,
}

/// A channel a person added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Channel {
    pub(super) name: String,
    pub(super) server: Server,
    /// Who has a level, but for the owner, who always has the highest.
    pub(super) accounts: BTreeMap<AccountId, Account>,
    /// The folders the bot may read for this channel, besides its own.
    pub(super) can_read: BTreeSet<PathBuf>,
    /// Every @ up to this message, in the channel or a thread of it, was
    /// kept in `waiting` or was none.
    pub(super) noticed: MessageId,
    /// The @s no turn took yet, in the order each asker first wrote one.
    pub(super) waiting: Vec<Ask>,
}

/// An account someone gave a level.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Account {
    pub(super) name: String,
    pub(super) bot: bool,
    /// Never [`Level::None`], which takes the account off the list.
    pub(super) level: Level,
}

/// An account with a level @ the bot. There is one for each asker and place
/// at a time, so nobody can make the list long by asking again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ask {
    /// The latest message that @s it there.
    pub(crate) message: MessageId,
    /// The thread it was written in; `None` for the channel itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) thread: Option<ChannelId>,
    pub(crate) asker: AccountId,
    /// What the asker might do when he wrote it.
    pub(crate) level: Level,
}

impl Discord {
    /// What `account` may do in `channel` now. Nothing else decides that.
    pub(super) fn level(&self, channel: ChannelId, account: AccountId) -> Level {
        match self.channels.get(&channel) {
            None => Level::None,
            Some(_) if account == self.owner.id => Level::Work,
            Some(channel) => channel
                .accounts
                .get(&account)
                .map_or(Level::None, |account| account.level),
        }
    }

    /// `owner` owns the app now. Whoever did before keeps no level.
    pub(super) fn is_of(&mut self, owner: Owner) {
        for channel in self.channels.values_mut() {
            channel.accounts.remove(&owner.id);
        }
        self.owner = owner;
    }

    /// Every message of `channel` up to `message` was read.
    pub(super) fn noticed(&mut self, channel: ChannelId, message: MessageId) {
        if let Some(channel) = self.channels.get_mut(&channel) {
            channel.noticed = channel.noticed.max(message);
        }
    }

    /// Someone @s the bot in `channel`. Returns whether that waits now.
    pub(super) fn notice(&mut self, channel: ChannelId, at: &At) -> bool {
        self.noticed(channel, at.message);
        let level = self.level(channel, at.asker);
        let Some(channel) = self
            .channels
            .get_mut(&channel)
            .filter(|_| level > Level::None)
        else {
            return false;
        };
        let ask = Ask {
            message: at.message,
            thread: at.thread,
            asker: at.asker,
            level,
        };
        let same = |waiting: &&mut Ask| (waiting.asker, waiting.thread) == (at.asker, at.thread);
        match channel.waiting.iter_mut().find(same) {
            Some(waiting) => *waiting = ask,
            None => channel.waiting.push(ask),
        }
        true
    }

    /// Takes the first @ that waits in `channel`, with the lower of the
    /// asker's levels then and now. One whose asker has none now goes too.
    pub(super) fn take_ask(&mut self, channel: ChannelId) -> Option<Ask> {
        loop {
            let waiting = &mut self.channels.get_mut(&channel)?.waiting;
            if waiting.is_empty() {
                return None;
            }
            let ask = waiting.remove(0);
            let level = ask.level.min(self.level(channel, ask.asker));
            if level > Level::None {
                return Some(Ask { level, ..ask });
            }
        }
    }
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
