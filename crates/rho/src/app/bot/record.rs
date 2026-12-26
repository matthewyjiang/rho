//! What the daemon keeps of the bot: its channels, what each account may do
//! in them, and the @s no turn took yet. No one's messages are in it.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use rho_protocol::{BotFace, BotLevel};
use serde::{Deserialize, Serialize};

use super::{
    approvals::Approval,
    ids::{AccountId, ApplicationId, ChannelId, MessageId, ServerId},
    owed::{Answering, Limits, Say, Talk},
    removal::Removal,
    service::{At, Refused, SavedTalk},
    there::FolderThere,
    work::Started,
};
use crate::paths::BotPlace;

impl Channel {
    /// One just added, whose messages up to `noticed` don't count.
    pub(super) fn new(name: String, server: Server, noticed: MessageId) -> Self {
        Self {
            link: std::sync::Arc::new(()),
            name,
            server,
            accounts: BTreeMap::new(),
            can_read: BTreeSet::new(),
            can_read_there: Vec::new(),
            noticed,
            waiting: Vec::new(),
            talk: None,
            earlier: Vec::new(),
            answering: None,
            to_say: Vec::new(),
            limits: Limits::default(),
            lead: None,
            last_handoff: None,
            handoffs: Vec::new(),
            approvals: Vec::new(),
            works: Vec::new(),
        }
    }
}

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
    /// What was removed and is still to be deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) removal: Option<Removal>,
}

impl Record {
    /// What the bot is called.
    pub(super) fn name(&self) -> Result<&str, Refused> {
        let bot = self.bot.as_ref().ok_or(Refused::NoBot)?;
        Ok(&bot.name)
    }

    /// The talk that `session` is in `place`. A subagent works in the talk's
    /// folder too and is none.
    pub(super) fn talk(&self, session: &str, place: BotPlace) -> Option<SavedTalk> {
        let bot = self.bot.as_ref()?;
        let (own, channel) = match place {
            BotPlace::Chat => (bot.chat.as_ref()?, None),
            BotPlace::Channel(id) => {
                let channel = bot.discord.as_ref()?.channels.get(&ChannelId(id))?;
                (&channel.talk.as_ref()?.session, Some(channel.name.clone()))
            }
        };
        (own == session).then(|| SavedTalk {
            bot: bot.name.clone(),
            channel,
        })
    }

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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Bot {
    pub(super) name: String,
    pub(super) face: BotFace,
    /// The session of its private chat, once it was opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) discord: Option<Discord>,
}

impl Bot {
    /// One that lives in Rho alone.
    pub(super) fn new(name: String, face: BotFace) -> Self {
        Self {
            name,
            face,
            chat: None,
            discord: None,
        }
    }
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
    /// A fresh identity even when the same channel is removed and added again.
    #[serde(skip)]
    pub(super) link: std::sync::Arc<()>,
    pub(super) name: String,
    pub(super) server: Server,
    /// Who has a level, but for the owner, who always has the highest.
    pub(super) accounts: BTreeMap<AccountId, Account>,
    /// The folders the bot may read for this channel, besides its own.
    pub(super) can_read: BTreeSet<PathBuf>,
    /// Those on linked machines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) can_read_there: Vec<FolderThere>,
    /// Every @ up to this message, in the channel or a thread of it, was
    /// kept in `waiting` or was none.
    pub(super) noticed: MessageId,
    /// The @s no turn took yet, in the order each asker first wrote one.
    pub(super) waiting: Vec<Ask>,
    /// The session that answers here, once there is one.
    pub(super) talk: Option<Talk>,
    /// The sessions that answered here before `talk`'s, which may still be
    /// there.
    pub(super) earlier: Vec<String>,
    /// The @ whose turn runs, or ran as Rho stopped.
    pub(super) answering: Option<Answering>,
    /// What Rho itself has yet to say here.
    pub(super) to_say: Vec<Say>,
    pub(super) limits: Limits,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) lead: Option<rho_protocol::SessionId>,
    /// Live handoffs can arrive before the catch-up read. Advancing `noticed`
    /// for one would skip ordinary questions still in that history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) last_handoff: Option<MessageId>,
    /// Never restore authority or store the Discord text across restarts.
    #[serde(skip)]
    pub(super) handoffs: Vec<super::handoff::Handoff>,
    /// The work asked for here that waits for a yes.
    #[serde(default)]
    pub(super) approvals: Vec<Approval>,
    /// The work that was approved.
    #[serde(default)]
    pub(super) works: Vec<Started>,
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
        let before = self.owner.id;
        for channel in self.channels.values_mut() {
            channel.accounts.remove(&owner.id);
            if owner.id != before {
                channel.handoffs.clear();
                channel.owes_nobody(before);
                channel.end_talk();
            }
        }
        self.owner = owner;
    }

    /// Every message of `channel` up to `message` was read.
    pub(super) fn noticed(&mut self, channel: ChannelId, message: MessageId) {
        if let Some(channel) = self.channels.get_mut(&channel) {
            channel.noticed = channel.noticed.max(message);
        }
    }

    /// A person wrote in `channel`. Returns whether that changes anything.
    pub(super) fn person_wrote(&mut self, channel: ChannelId) -> bool {
        let channel = self.channels.get_mut(&channel);
        channel.is_some_and(Channel::person_wrote)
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
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
