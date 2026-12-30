//! The daemon's bot: its record, and where its connection stands.

use rho_gateways::discord::ids::{AccountId, ChannelId, MessageId, RoleId, ServerId};
use rho_gateways::discord::{
    api::{Api, ApiError},
    gateway::Routes,
    history::Replay,
    Hosts,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    future::Future,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak},
};

use rho_protocol::{BotConnection, BotState, ErrorCode, RpcError};
use rho_providers::credentials::CredentialStore;
use tokio::sync::{watch, Notify};

use super::{
    record::{self, Channel, Discord, Identity, Record},
    registry::Directory,
    reminder::Tallies,
    shown::NAME_CHARS,
    work::MOST_OPEN_APPROVALS,
};
use crate::paths::BotRoot;
use rho_other_agents::question_id::QuestionId;

pub use super::record::{bot_sessions, is_saved_chat, saved_talk, SavedTalk};

/// What Discord calls the permission to read what was written before.
pub(super) const HISTORY: &str = "Read Message History";

/// Tells the name of the lead whose folder this is.
pub type LeadName = Box<dyn Fn(&Path) -> Option<String> + Send + Sync>;

/// Why a request about the bot was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("this Rho has no bot; add one with `rho bot add`")]
    NoBot,
    #[error("choose a bot with `rho bot --id <id>`; `rho bot list` shows their IDs")]
    ChooseBot,
    #[error("a bot is being added; try again in a moment")]
    Creating,
    #[error("that bot is gone or unknown; check `rho bot list`")]
    UnknownBot,
    #[error("another bot on this machine uses that Discord application")]
    ApplicationInUse,
    #[error("a bot needs a name")]
    NoName,
    #[error("a bot's name can have {NAME_CHARS} characters; this one has {0}")]
    LongName(usize),
    #[error("this Rho does not know that face")]
    UnknownFace,
    #[error("{0}")]
    Picture(String),
    #[error("the bot is not on Discord; add it there with `rho bot add discord`")]
    NotOnDiscord,
    #[error("that is not a token; copy it from the Bot page of your app")]
    NotAToken,
    #[error("Discord doesn't know this token; copy it again from the Bot page of your app")]
    BadToken,
    #[error(
        "this app belongs to a team; a bot needs an app of your own, whose owner is one person"
    )]
    Team,
    #[error("this Rho already has a bot, {0}; remove it first")]
    AnotherBot(String),
    #[error("Rho is not connected to Discord now")]
    NotConnected,
    #[error("`{0}` is not a Discord id")]
    Id(String),
    #[error("that is not a text channel of a server the bot is on")]
    NotAChannel,
    #[error("the bot needs the permission {HISTORY} there")]
    NoHistory,
    #[error("that channel is not added")]
    NotAdded,
    #[error("the bot is yours, so you can always start work")]
    Owner,
    #[error("no account on Discord has this id")]
    NoAccount,
    #[error("the channel or this setting changed; look at it again, then try again")]
    ApprovalChanged,
    #[error("work from a channel can run in Supervised, Allow edits, Auto or Bypass")]
    NotADefaultMode,
    #[error("the level of that account changed meanwhile; try again")]
    LevelChanged,
    #[error("that account can't start work there")]
    MayNotStart,
    #[error(
        "this channel has no designated lead; the bot's owner sets one with \
         `rho bot lead <channel> <session>`"
    )]
    NoLead,
    #[error(
        "it takes a new message in the channel itself, not in a thread, in which an account that \
         can start work @s the bot's own account, not its role, while it is connected"
    )]
    NotDirect,
    #[error("this message has its request already; another one needs a new message")]
    AlreadyRequested,
    #[error(
        "{MOST_OPEN_APPROVALS} requests of that account wait for an answer here already, \
         the most there can be"
    )]
    TooManyOpen,
    #[error("that session does other work of the bot's already")]
    OtherWork,
    #[error("no work with that id goes on here: it ended, the owner took it over, or it isn't this channel's")]
    NoOpenWork,
    #[error("it runs on a linked machine, where only the owner can stop it, in its session")]
    OnLinkedMachine,
    #[error("someone in the channel had it stopped")]
    HadStopped,
    #[error("this question is not open any more")]
    NotAsked,
    #[error("this is being started already")]
    Deciding,
    #[error("the bot can't read that folder anyway")]
    NotReadable,
    #[error("this Rho does not know that level")]
    UnknownLevel,
    #[error("this Rho does not know that part of a bot")]
    UnknownPart,
    #[error("what was removed of the bot is still being deleted: {0}")]
    Removing(String),
    #[error("could not delete everything yet, which Rho tries again: {0}")]
    NotRemoved(String),
    #[error("{0}")]
    Folder(String),
    /// A folder that can't be read, by now or for now, and why.
    #[error("{0}")]
    FolderAway(String),
    #[error(transparent)]
    Discord(ApiError),
    #[error("could not read the bot's token: {0}")]
    TokenNotRead(String),
    #[error("could not save the bot: {0}")]
    NotSaved(String),
    /// The state file, and why it can't be read.
    #[error("{0}")]
    Unreadable(String),
}

impl Refused {
    /// Whether Discord would answer the same request so again.
    pub fn is_lasting(&self) -> bool {
        matches!(
            self,
            Self::Discord(ApiError::NotShown | ApiError::NotAllowed | ApiError::Refused(_))
        )
    }
}

impl From<ApiError> for Refused {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::BadToken => Self::BadToken,
            error => Self::Discord(error),
        }
    }
}

impl From<Refused> for RpcError {
    fn from(refused: Refused) -> Self {
        let code = match refused {
            Refused::NotSaved(_)
            | Refused::NotRemoved(_)
            | Refused::TokenNotRead(_)
            | Refused::Unreadable(_) => ErrorCode::InternalError,
            Refused::Discord(_) | Refused::NotConnected => ErrorCode::HostCallFailed,
            _ => ErrorCode::InvalidParams,
        };
        Self::new(code, refused.to_string())
    }
}

/// The machine's bot, if it has one. Cheap to clone; clones share it.
#[derive(Clone)]
pub struct Bots(pub(super) Arc<Shared>);

pub(super) struct Shared {
    /// The rho home, symlinks followed.
    pub(super) rho_home: PathBuf,
    pub(super) identity: Identity,
    pub(super) directory: OnceLock<Weak<Directory>>,
    /// Why the state file could not be read, which then takes no change.
    unreadable: Option<String>,
    pub(super) discord: DiscordApi,
    pub(super) find: crate::FindMachine,
    pub(super) unix_ms: fn() -> u64,
    pub(super) credentials: Arc<dyn CredentialStore>,
    pub(super) lead_name: Arc<LeadName>,
    state: Mutex<State>,
    /// Held while the bot is added, and while what was removed is deleted, so
    /// its token and its record are of one bot.
    pub(super) signing: tokio::sync::Mutex<()>,
    /// Serializes sign-in pictures with replacements, without blocking saves.
    pub(super) uploading: tokio::sync::Mutex<()>,
    /// Held while a channel's history is read and while a level is raised,
    /// so no older @ gets the raised one.
    pub(super) reading: tokio::sync::Mutex<()>,
    /// Told when the bot is another, or has another token.
    pub(super) signed_in: Notify,
    /// Told when a server is to be looked at or a channel's history read.
    pub(super) behind: Notify,
    /// Told when an @ starts to wait, or the record changes otherwise.
    changed: Notify,
    /// Held while a channel's session is found or started.
    pub(super) opening: tokio::sync::Mutex<()>,
    /// The questions a person answered, until the record has that.
    pub(super) deciding: Mutex<HashSet<QuestionId>>,
    shown: watch::Sender<Arc<BotState>>,
    pub(super) reminded: Tallies,
}

pub(super) struct State {
    pub(super) record: Record,
    pub(super) live: Live,
}

/// What Rho knows until it stops.
pub(super) struct Live {
    /// Asks Discord as the bot, once its token was read.
    pub(super) api: Option<Arc<Api>>,
    pub(super) connection: BotConnection,
    /// The servers the bot is on, as the connection told.
    pub(super) servers: BTreeMap<ServerId, LiveServer>,
    /// The channel each public thread is of.
    pub(super) threads: Routes,
    /// How each added channel is read; the history of one not here is still
    /// to be asked for.
    pub(super) reading: HashMap<ChannelId, Reading>,
    /// The added channels the bot can't read, whose @s wait until it can.
    pub(super) unreadable: HashMap<ChannelId, Why>,
    /// The permission to write that the bot lacks in an added channel or its
    /// threads, as Discord calls it.
    pub(super) unwritable: HashMap<ChannelId, &'static str>,
    /// The channels a task of the daemon answers in now (see
    /// [`Bots::attend`]).
    pub(super) attended: BTreeSet<ChannelId>,
    /// The servers whose channels changed since Rho looked.
    pub(super) changed: BTreeSet<ServerId>,
    pub(super) refreshing: Option<ServerId>,
    /// Why what was removed could not all be deleted at the last try.
    pub(super) removal_failed: Option<String>,
}

/// Why the bot can't read a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    /// Discord doesn't show it the channel, which may be gone.
    Missing,
    /// It sees only what is written while it is connected.
    NoHistory,
}

pub(super) struct LiveServer {
    pub(super) name: String,
    /// The bot's own role there.
    pub(super) role: Option<RoleId>,
    pub(super) avatars: super::backlog::MemberAvatars,
}

/// How the messages of a channel are read: from its history once, then as
/// the connection brings them.
pub(super) struct Reading {
    /// The @s the connection brought since the history was asked for, which
    /// come after those in it, as [`At::replaces`] says; `None` once it is
    /// read.
    pub(super) heard: Option<Vec<(At, Option<super::handoff::LiveRequest>)>>,
    /// The messages the history had, which the connection may bring too.
    pub(super) replay: Replay,
}

/// An account @s the bot, in a channel or this thread of it.
#[derive(Clone, Copy, Debug)]
pub(super) struct At {
    pub(super) message: MessageId,
    pub(super) thread: Option<ChannelId>,
    pub(super) asker: AccountId,
}

impl At {
    /// Whether it takes the place of `earlier`: only the latest @ of an
    /// account waits in each place, so nobody makes a list long.
    pub(super) fn replaces(&self, earlier: &Self) -> bool {
        (self.asker, self.thread) == (earlier.asker, earlier.thread)
    }
}

impl Default for Reading {
    fn default() -> Self {
        Self {
            heard: Some(Vec::new()),
            replay: Replay::default(),
        }
    }
}

impl Live {
    pub(super) fn is_connected(&self) -> bool {
        self.connection == BotConnection::Connected
    }

    /// Whether the bot can read `channel` now, as far as Rho knows.
    pub(super) fn can_read(&self, channel: ChannelId) -> bool {
        self.is_connected() && !self.unreadable.contains_key(&channel)
    }

    /// The connection as clients are told of it. The servers come one by one
    /// after it stands, and no level can be raised in a channel before its
    /// server is there, so it is `connecting` until each came.
    pub(super) fn shown_connection(&self, discord: &Discord) -> BotConnection {
        let is_there = |(id, channel): (&ChannelId, &Channel)| {
            self.unreadable.contains_key(id) || self.servers.contains_key(&channel.server.id)
        };
        match self.is_connected() && !discord.channels.iter().all(is_there) {
            true => BotConnection::Connecting,
            false => self.connection.clone(),
        }
    }
}

impl Default for Live {
    fn default() -> Self {
        Self {
            api: None,
            connection: BotConnection::Connecting,
            servers: BTreeMap::new(),
            threads: Routes::default(),
            reading: HashMap::new(),
            unreadable: HashMap::new(),
            unwritable: HashMap::new(),
            changed: BTreeSet::new(),
            attended: BTreeSet::new(),
            refreshing: None,
            removal_failed: None,
        }
    }
}

#[derive(Clone)]
pub struct DiscordApi {
    pub hosts: Hosts,
    pub upgrade: fn() -> reqwest::ClientBuilder,
    pub version: &'static str,
}

impl Bots {
    /// The bot saved in the daemon's `state_dir`.
    pub fn open(
        state_dir: &Path,
        rho_home: &Path,
        credentials: Arc<dyn CredentialStore>,
        lead_name: LeadName,
        discord: DiscordApi,
        find: crate::FindMachine,
        unix_ms: fn() -> u64,
    ) -> Self {
        let mut identity = Identity::new(state_dir, BotRoot::Legacy);
        let record = identity.read().map_err(|error| {
                let why = format!("could not read {}: {error:#}", identity.file.display());
                tracing::error!(target: "rho_coding_agent::app::bot::service", "{why}; the bot stays offline until it is repaired or deleted and Rho starts again");
                why
        });
        let home = rho_other_agents::paths::canonicalize(rho_home)
            .unwrap_or_else(|_| rho_home.to_path_buf());
        Self::new(
            home,
            credentials,
            Arc::new(lead_name),
            discord,
            find,
            unix_ms,
            (identity, record),
        )
    }

    pub(super) fn named(&self, identity: Identity, record: Record) -> Self {
        Self::new(
            self.0.rho_home.clone(),
            self.0.credentials.clone(),
            self.0.lead_name.clone(),
            self.0.discord.clone(),
            self.0.find,
            self.0.unix_ms,
            (identity, Ok(record)),
        )
    }

    fn new(
        rho_home: PathBuf,
        credentials: Arc<dyn CredentialStore>,
        lead_name: Arc<LeadName>,
        discord: DiscordApi,
        find: crate::FindMachine,
        unix_ms: fn() -> u64,
        (identity, saved): (Identity, Result<Record, String>),
    ) -> Self {
        let (record, unreadable) = match saved {
            Ok(record) => (record, None),
            Err(why) => (Record::default(), Some(why)),
        };
        let live = Live::default();
        Self(Arc::new(Shared {
            rho_home,
            identity,
            directory: OnceLock::new(),
            unreadable,
            discord,
            find,
            unix_ms,
            credentials,
            lead_name,
            state: Mutex::new(State { record, live }),
            uploading: tokio::sync::Mutex::default(),
            signing: tokio::sync::Mutex::default(),
            reading: tokio::sync::Mutex::default(),
            signed_in: Notify::new(),
            behind: Notify::new(),
            changed: Notify::new(),
            opening: tokio::sync::Mutex::default(),
            deciding: Mutex::default(),
            shown: watch::Sender::default(),
            reminded: Tallies::default(),
        }))
    }

    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        // A change that panicked halfway left the last whole record saved,
        // and each is a few field writes.
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Refuses when the state file could not be read, whose bot must not
    /// look like none.
    pub(super) fn readable(&self) -> Result<(), Refused> {
        match &self.0.unreadable {
            None => Ok(()),
            Some(why) => Err(Refused::Unreadable(why.clone())),
        }
    }

    /// Makes a change someone asked for: it holds only once it is saved.
    pub(super) fn change<T>(
        &self,
        change: impl FnOnce(&mut Record, &Live) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        self.readable()?;
        let mut state = self.state();
        if self.0.directory.get().is_some() && (self.retired() || self.directory().is_none()) {
            return Err(Refused::UnknownBot);
        }
        let State { record, live } = &mut *state;
        let before = record.clone();
        let before_picture = before.bot.as_ref().and_then(|bot| bot.picture);
        let changed = change(record, live).and_then(|answer| {
            if *record != before {
                self.save(record)
                    .map_err(|error| Refused::NotSaved(error.to_string()))?;
                if record.bot.is_none() && record.removal.is_none() {
                    self.retire();
                }
                // Told of a change that is taken back, one who retries it
                // would do so without a pause.
                self.tell_changed();
            }
            Ok(answer)
        });
        if changed.is_err() {
            *record = before;
        }
        let replaced = before_picture
            .filter(|id| Some(*id) != state.record.bot.as_ref().and_then(|bot| bot.picture));
        drop(state);
        if let Some(id) = replaced {
            super::picture_file::remove(&self.0.identity, id);
        }
        self.publish();
        changed
    }

    /// Saves a change that happened, which a restart forgets when it can't be.
    pub(super) fn save_or_warn(&self, record: &Record) {
        if let Err(error) = self.save(record) {
            tracing::warn!(target: "rho_coding_agent::app::bot::service", %error, "could not save the bot");
        }
    }

    fn save(&self, record: &Record) -> io::Result<()> {
        record::save(&self.0.identity.file, self.id(), record).map_err(io::Error::other)
    }

    /// Saves how far the channels were read as the daemon stops, which a
    /// message that was no @ leaves unsaved.
    pub(super) fn save_noticed(&self) {
        let state = self.state();
        if state.record.bot.is_some() {
            self.save_or_warn(&state.record);
        }
    }

    pub fn tell_changed(&self) {
        self.0.changed.notify_waiters();
    }

    /// Resolves once an @ starts to wait or the record changes otherwise
    /// from now on, subscribed when called.
    pub fn changed(&self) -> impl Future<Output = ()> + '_ {
        self.0.changed.notified()
    }

    /// The folder of `channel`'s session.
    pub fn folder(&self, channel: ChannelId) -> PathBuf {
        self.chat_folder().join(channel.to_string())
    }

    /// The bot as it stands, and each later change.
    pub fn follow(&self) -> Result<watch::Receiver<Arc<BotState>>, Refused> {
        self.readable()?;
        let followed = self.0.shown.subscribe();
        self.publish();
        Ok(followed)
    }

    /// Tells the followers how the bot stands, if that changed.
    pub(super) fn publish(&self) {
        let directory = self.directory();
        if self.0.shown.receiver_count() == 0 && directory.is_none() {
            return;
        }
        let changed = self.0.shown.send_if_modified(|current| {
            let next = self.shown();
            let differs = **current != next;
            if differs {
                *current = Arc::new(next);
            }
            differs
        });
        if changed {
            if let Some(directory) = directory {
                directory.notify();
            }
        }
    }
}
