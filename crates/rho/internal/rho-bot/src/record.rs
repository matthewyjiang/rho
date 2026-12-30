//! What the daemon keeps of the bot: its channels, what each account may do
//! in them, and the @s no turn took yet. Only pending work retains a requester’s captured text.

use rho_gateways::discord::ids::{AccountId, ApplicationId, ChannelId, MessageId, ServerId};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

use rho_protocol::{BotFace, BotLevel, Place};
use serde::{Deserialize, Serialize};

use super::{
    approvals::Pending,
    modes::DefaultMode,
    owed::{Answering, Limits, Say, Sentence, Talk},
    removal::Removal,
    service::{At, Refused},
    there::FolderThere,
    work::Started,
};
use crate::paths::{BotPlace, BotRoot};
use uuid::Uuid;

/// Keep the legacy record at the top level. An empty identified record is a
/// tombstone: neither the old ID nor its unqualified address can be reused.
#[derive(Serialize, Deserialize)]
struct Stored<T> {
    #[serde(default)]
    id: Option<String>,
    #[serde(flatten)]
    record: T,
}

pub(super) struct Identity {
    pub(super) root: BotRoot,
    pub(super) id: Uuid,
    pub(super) file: PathBuf,
    pub(super) retired: std::sync::atomic::AtomicBool,
}

impl Identity {
    pub(super) fn new(dir: &Path, root: BotRoot) -> Self {
        Self {
            root,
            id: match root {
                BotRoot::Legacy => Uuid::new_v4(),
                BotRoot::Named(id) => id,
            },
            file: file(dir, root),
            retired: Default::default(),
        }
    }

    pub(super) fn read(&mut self) -> anyhow::Result<Record> {
        let (id, record) = load(&self.file, self.root)?;
        if let Some(id) = id {
            self.id = id;
            *self.retired.get_mut() = record == Record::default();
        } else if record != Record::default() {
            // Persist adoption before exposing the ID, including during cleanup.
            save(&self.file, self.id, &record)?;
        }
        Ok(record)
    }
}

fn file(dir: &Path, root: BotRoot) -> PathBuf {
    match root {
        BotRoot::Legacy => dir.join("bot.json"),
        BotRoot::Named(id) => dir.join(format!("bot-{id}.json")),
    }
}

pub(super) fn named(dir: &Path) -> anyhow::Result<Vec<Uuid>> {
    let mut ids = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ids),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let name = entry?.file_name();
        let name = name.to_string_lossy();
        if let Some(text) = name
            .strip_prefix("bot-")
            .and_then(|n| n.strip_suffix(".json"))
        {
            if Uuid::try_parse(text).is_ok() {
                ids.push(super::canonical_id(text)?);
            }
        }
    }
    Ok(ids)
}

pub fn canonical_id(text: &str) -> anyhow::Result<Uuid> {
    let id = Uuid::parse_str(text)?;
    anyhow::ensure!(id.to_string() == text && !id.is_nil(), "invalid bot ID");
    Ok(id)
}

fn load(path: &Path, root: BotRoot) -> anyhow::Result<(Option<Uuid>, Record)> {
    match path.symlink_metadata() {
        Ok(meta) => anyhow::ensure!(meta.is_file(), "not a regular bot record"),
        Err(error) if error.kind() == io::ErrorKind::NotFound && root == BotRoot::Legacy => {
            return Ok((None, Record::default()));
        }
        Err(error) => return Err(error.into()),
    }
    let Stored { id, mut record }: Stored<Record> = serde_json::from_slice(&fs::read(path)?)?;
    let id = id.as_deref().map(canonical_id).transpose()?;
    if let BotRoot::Named(expected) = root {
        anyhow::ensure!(id == Some(expected), "bot record has the wrong ID");
    }
    if let Some(removal) = &record.removal {
        anyhow::ensure!(removal.whole == record.bot.is_none(), "invalid bot removal");
    }
    // v3.35.0 stored no live source. Only the requester survives the upgrade.
    if let Ok(discord) = record.discord_mut() {
        for channel in discord.channels.values_mut() {
            for expired in std::mem::take(&mut channel.expired) {
                channel.say(expired.ask, Sentence::Expired);
            }
            if let Some(turn) = channel.answering.take_if(|turn| !turn.legacy.is_empty()) {
                channel.say(turn.ask, Sentence::Expired);
            }
        }
    }
    Ok((id, record))
}

pub(super) fn save(path: &Path, id: Uuid, record: &Record) -> anyhow::Result<()> {
    let stored = Stored {
        id: Some(id.to_string()),
        record,
    };
    state_file::write_over_leftover(path, &stored)
}

/// What is saved of the bot of `rho_home`: nothing where that is gone or
/// can't be read.
fn saved(rho_home: &Path, root: BotRoot) -> Record {
    let path = file(&rho_other_agents::paths::daemon_state_dir(rho_home), root);
    load(&path, root)
        .map(|(_, record)| record)
        .unwrap_or_default()
}

/// A session in which the machine's bot talks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedTalk {
    /// What the bot is called.
    pub bot: String,
    /// The name of the channel it answers in; none in the private chat.
    pub channel: Option<String>,
}

/// The talk that `session` is, which works in `workspace`.
pub fn saved_talk(session: &str, workspace: &Path) -> Option<SavedTalk> {
    let rho_home = rho_other_agents::paths::rho_dir().ok()?;
    // The folder first, which spares other sessions the read.
    let (root, place) = crate::paths::bot_address(workspace, &rho_home)?;
    saved(&rho_home, root).talk(session, place)
}

/// Whether `session`, which works in `workspace`, is the private chat of this
/// machine's bot.
pub fn is_saved_chat(session: &str, workspace: &Path) -> bool {
    let Ok(rho_home) = rho_other_agents::paths::rho_dir() else {
        return false;
    };
    // The folder first, which spares other sessions the read.
    let Some((root, BotPlace::Chat)) = crate::paths::bot_address(workspace, &rho_home) else {
        return false;
    };
    saved(&rho_home, root)
        .bot
        .and_then(|bot| bot.chat)
        .as_deref()
        == Some(session)
}

/// Read the record for this folder alone. If it is gone or unreadable,
/// its person can still find the old conversations to read or delete.
pub fn bot_sessions(rho_home: &Path, root: BotRoot) -> BTreeSet<String> {
    sessions_of(&saved(rho_home, root)).collect()
}

pub(super) fn claimed_sessions(record: &Record) -> impl Iterator<Item = String> + '_ {
    let channels = record
        .discord()
        .ok()
        .into_iter()
        .flat_map(|discord| discord.channels.values());
    let earlier = channels.flat_map(|channel| channel.earlier.iter().cloned());
    let work = record
        .discord()
        .ok()
        .into_iter()
        .flat_map(|discord| discord.channels.values())
        .flat_map(|channel| channel.works.iter().map(|work| work.session.clone()));
    sessions_of(record).chain(earlier).chain(work)
}

fn sessions_of(record: &Record) -> impl Iterator<Item = String> + '_ {
    let channels = record.discord().ok().into_iter();
    let channels = channels.flat_map(|discord| discord.channels.values());
    let talks = channels.filter_map(|channel| channel.talk.as_ref());
    let talks = talks.map(|talk| talk.session.clone());
    let chat = record.bot.as_ref().and_then(|bot| bot.chat.clone());
    let removed = record.removal.iter();
    let removed = removed.flat_map(|removal| removal.sessions().cloned());
    talks.chain(chat).chain(removed)
}

impl Channel {
    pub(super) fn take_shell_access(&mut self) {
        self.shell_access = false;
        self.shell_link = std::sync::Arc::new(());
    }

    /// One just added, whose messages up to `noticed` don't count.
    pub(super) fn new(name: String, server: Server, noticed: MessageId) -> Self {
        Self {
            work_approval: Approval::default(),
            post_approval: Approval::default(),
            default_mode: DefaultMode::default(),
            shell_access: false,
            shell_link: std::sync::Arc::new(()),
            web_access: false,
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
            expired: Vec::new(),
            pending: Vec::new(),
            works: Vec::new(),
            handed: Vec::new(),
            watches: Vec::new(),
        }
    }
}

/// What an account may do in a channel, each level more than the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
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
    /// Keep even fields a newer daemon added when saving unrelated edits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) look: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) picture: Option<Uuid>,
    /// The session of its private chat, once it was opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) discord: Option<Discord>,
    /// Its place among the bots; none in a record from before places.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) place: Option<Place>,
}

impl Bot {
    /// One that lives in Rho alone, after the bots of earlier seconds.
    pub(super) fn new(name: String, face: BotFace, id: Uuid, unix_ms: fn() -> u64) -> Self {
        let now = unix_ms() / 1000;
        Self {
            name,
            face,
            look: None,
            picture: None,
            chat: None,
            discord: None,
            place: Some(Place::since(now, &id.to_string())),
        }
    }
}

/// The bot on Discord.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Discord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) upload: Option<super::picture::Upload>,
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

/// Whether the owner decides first. The revision changes with each choice,
/// and even when a channel is removed and linked again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Approval {
    pub(super) required: bool,
    pub(super) revision: String,
}

impl Approval {
    pub(super) fn new(required: bool) -> Self {
        Self {
            required,
            revision: Uuid::new_v4().to_string(),
        }
    }

    /// Replaces the choice the owner saw as `revision`, and no later one.
    pub(super) fn change(&mut self, revision: &str, required: bool) -> Result<(), Refused> {
        if self.revision != revision {
            return Err(Refused::ApprovalChanged);
        }
        *self = Self::new(required);
        Ok(())
    }
}

impl Default for Approval {
    fn default() -> Self {
        Self::new(/*required*/ true)
    }
}

/// A channel a person added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Channel {
    #[serde(default)]
    pub(super) work_approval: Approval,
    /// Before the private chat posts here. A change ends a post that waits.
    #[serde(default)]
    pub(super) post_approval: Approval,
    #[serde(default)]
    pub(super) default_mode: DefaultMode,
    /// Whether its session may run commands, in a sandbox.
    #[serde(default)]
    pub(super) shell_access: bool,
    /// Another one whenever that is taken away, which ends a request to allow
    /// it that still checks whether this machine can.
    #[serde(skip)]
    pub(super) shell_link: std::sync::Arc<()>,
    /// Whether its session may search the web and read public pages.
    #[serde(default)]
    pub(super) web_access: bool,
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
    #[serde(default)]
    pub(super) pending: Vec<Pending>,
    #[serde(default, skip_serializing, rename = "approvals")]
    expired: Vec<Expired>,
    /// The work that was approved.
    #[serde(default)]
    pub(super) works: Vec<Started>,
    /// The messages to the lead whose reply is still to come or to be told.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) handed: Vec<super::handoff::Handed>,
    /// The pull requests watched for someone here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) watches: Vec<super::watching::Watch>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Expired {
    ask: Ask,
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
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ask {
    #[serde(skip)]
    pub(super) live: Option<super::handoff::LiveRequest>,
    /// The latest message that @s it there.
    pub message: MessageId,
    /// The thread it was written in; `None` for the channel itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ChannelId>,
    pub asker: AccountId,
    /// What the asker might do when he wrote it.
    pub level: Level,
}

// Losing permission to request work does not change which message a reply answers.
impl Eq for Ask {}
impl PartialEq for Ask {
    fn eq(&self, other: &Self) -> bool {
        (self.message, self.thread, self.asker, self.level)
            == (other.message, other.thread, other.asker, other.level)
    }
}

impl Ask {
    /// It for a turn that tells how what it asked for ended, from which its
    /// asker can't have more started.
    pub(super) fn for_its_end(&self) -> Self {
        Self {
            live: None,
            level: Level::Ask,
            ..self.clone()
        }
    }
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
                channel.invalidate_requests();
                channel.work_approval = Approval::default();
                channel.post_approval = Approval::default();
                channel.default_mode = DefaultMode::default();
                channel.take_shell_access();
                channel.web_access = false;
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
    pub(super) fn notice(
        &mut self,
        channel: ChannelId,
        at: &At,
        live: Option<super::handoff::LiveRequest>,
    ) -> bool {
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
            live,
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

use rho_atomic_file::state_file;
