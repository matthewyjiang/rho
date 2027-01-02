//! `rho/bot/*`: the machine's bots. Its person talks to it in a private chat,
//! a session of its own, and it can also be on Discord, where people @ it in
//! a channel: the daemon signs in there as it, and keeps its channels and
//! what each account may do in them.
//! Discord's ids travel as strings; its names are other people's text,
//! which the daemon cleans of control characters.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    bot_look, BotApprovalSetting, BotLook, BotPicture, DaemonId, DaemonIdentity, PermissionMode,
    SecretValue, SessionId,
};

/// Read the bots, and follow them: from then on the connection hears
/// [`BOT_CHANGED`].
pub const BOT_GET: &str = "rho/bot/get";

/// Add a bot that lives in Rho alone, until [`BOT_DISCORD_ADD`] puts it on
/// Discord. Use [`BotAddParams::additional`] to allow more than one.
pub const BOT_ADD: &str = "rho/bot/add";

/// Change the bot's name, its face, or both.
pub const BOT_SET: &str = "rho/bot/set";

/// Open the bot's private chat, started if there is none yet or it was
/// deleted. Attach to it to read it, or to prompt it.
pub const BOT_OPEN: &str = "rho/bot/open";

/// Put the bot on Discord, signed in with this token. A machine without a
/// bot gets one, with the name it has there. A bot is one Discord app:
/// another token of it replaces the one it has, and another app's is
/// refused.
pub const BOT_DISCORD_ADD: &str = "rho/bot/discord/add";

/// Read what deleting the bot, or a part of it, would delete: what to show
/// before [`BOT_REMOVE`], [`BOT_DISCORD_REMOVE`] or [`BOT_CHANNEL_REMOVE`].
pub const BOT_REMOVAL: &str = "rho/bot/removal";

/// Take the bot off Discord, and delete its token and all that
/// [`BOT_CHANNEL_REMOVE`] deletes of each channel. The bot stays, and so do
/// its private chat and its memory.
pub const BOT_DISCORD_REMOVE: &str = "rho/bot/discord/remove";

/// Delete the bot and everything Rho holds of it: its private chat, its
/// memory, its folder, and all that [`BOT_DISCORD_REMOVE`] deletes. Sessions
/// it started stay. It answers once all is deleted. What fails is tried again,
/// after a restart too, and [`BotState::removal_waits`] says why meanwhile.
pub const BOT_REMOVE: &str = "rho/bot/remove";

/// List the channels the bot can see on its servers.
pub const BOT_CHANNELS: &str = "rho/bot/channels";

/// Add a channel, in which only the bot's owner may ask at first.
pub const BOT_CHANNEL_ADD: &str = "rho/bot/channel/add";

/// Remove a channel, and delete its conversations and its folder. The bot's
/// memory stays, which it has for all its channels.
pub const BOT_CHANNEL_REMOVE: &str = "rho/bot/channel/remove";

/// List who wrote in an added channel of late, with everyone who has a
/// level there.
pub const BOT_CHANNEL_WRITERS: &str = "rho/bot/channel/writers";

/// Set what an account may do in an added channel.
pub const BOT_CHANNEL_LEVEL: &str = "rho/bot/channel/level";

/// Show or change the local lead designated for an added channel.
pub const BOT_CHANNEL_LEAD: &str = "rho/bot/channel/lead";
/// Set whether the owner approves each work request in this channel.
pub const BOT_CHANNEL_WORK_APPROVAL: &str = "rho/bot/channel/work_approval";
/// Set whether the owner confirms each post of the private chat to this channel.
pub const BOT_CHANNEL_POST_APPROVAL: &str = "rho/bot/channel/post_approval";
/// Set the loosest mode that work started from this channel runs in.
pub const BOT_CHANNEL_DEFAULT_MODE: &str = "rho/bot/channel/default_mode";

/// Let the bot run commands in a sandbox for an added channel, or no longer,
/// or only ask whether this machine can.
pub const BOT_CHANNEL_SHELL_ACCESS: &str = "rho/bot/channel/shell_access";

/// Let the bot search the web and read public pages in an added channel, or
/// no longer.
pub const BOT_CHANNEL_WEB_ACCESS: &str = "rho/bot/channel/web_access";

/// Let the bot read a folder for an added channel, or no longer.
pub const BOT_CHANNEL_CAN_READ: &str = "rho/bot/channel/can_read";

/// Open the session that answers in an added channel, started if there is
/// none yet. Attach to it to read it, or to prompt it.
pub const BOT_CHANNEL_OPEN: &str = "rho/bot/channel/open";

/// The bot changed: sent, whole, to each connection that read it with
/// [`BOT_GET`].
pub const BOT_CHANGED: &str = "rho/bot/changed";

/// Stable opaque identity on one machine, independent of the bot's name and Discord app.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct BotId(String);

impl BotId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for BotId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A bot or the unfinished deletion of one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotEntry {
    pub id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<Bot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removal_waits: Option<String>,
}

impl BotEntry {
    pub fn new(id: BotId, bot: Option<Bot>, removal_waits: Option<String>) -> Self {
        Self {
            id,
            bot,
            removal_waits,
        }
    }
}

/// With [`super::DaemonFeature::MultipleBots`], use `bots`, including when empty.
/// Otherwise use the legacy `bot` and `removal_waits` fields.
///
/// NEXT_MAJOR(rho-protocol): remove the singleton projection and require selectors.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotState {
    /// The full roster for [`BOT_GET`] and [`BOT_CHANGED`]. Exactly the affected
    /// entry for [`BOT_ADD`] and [`BOT_DISCORD_ADD`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bots: Vec<BotEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<Bot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removal_waits: Option<String>,
}

impl BotState {
    /// Builds the singleton projection for older clients.
    pub fn new(bot: Option<Bot>, removal_waits: Option<String>) -> Self {
        Self {
            bot,
            removal_waits,
            bots: Vec::new(),
        }
    }
}

/// The machine's bot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct Bot {
    pub name: String,
    /// The look's matching face or Chat for shapes without one.
    pub face: BotFace,
    /// Draw `face` if absent, unreadable or of an unknown shape.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bot_look::received"
    )]
    pub look: Option<BotLook>,
    /// The session of its private chat; absent until it is first opened, and
    /// once that session was deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<SessionId>,
    /// The bot on Discord; absent for one that isn't there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discord: Option<BotDiscord>,
    /// Its place among the bots, the earliest first: when it was added, until
    /// the person moves it. Absent for a bot added before the daemon kept
    /// it, whose place is [`super::Place::since`] 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<super::Place>,
}

impl Bot {
    /// Builds a bot without a custom look or place.
    pub fn new(
        name: impl Into<String>,
        face: BotFace,
        chat: Option<SessionId>,
        discord: Option<BotDiscord>,
    ) -> Self {
        Self {
            name: name.into(),
            face,
            look: None,
            chat,
            discord,
            place: None,
        }
    }

    /// It, at `place` among the bots.
    #[must_use]
    pub fn at_place(self, place: Option<super::Place>) -> Self {
        Self { place, ..self }
    }
}

pub use super::bot_look::BotFace;

/// The machine's bot on Discord, and where it stands there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotDiscord {
    /// The id of its Discord app.
    pub application: String,
    /// The name of the app's owner, who may ask in every channel.
    pub owner: String,
    /// The link that adds it to a server.
    pub invite: String,
    pub connection: BotConnection,
    /// Why the latest requested picture has not reached Discord yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture_waits: Option<String>,
    /// The servers it is on, by name, as far as Discord told.
    pub servers: Vec<BotServer>,
    /// The channels added, by server and name.
    pub channels: Vec<BotChannel>,
}

impl BotDiscord {
    /// A bot not connected yet, with no channel, until those are set.
    pub fn new(
        application: impl Into<String>,
        owner: impl Into<String>,
        invite: impl Into<String>,
    ) -> Self {
        Self {
            application: application.into(),
            owner: owner.into(),
            invite: invite.into(),
            connection: BotConnection::Connecting,
            picture_waits: None,
            servers: Vec::new(),
            channels: Vec::new(),
        }
    }
}

/// How the bot's connection to Discord stands. Protocol minors may add
/// kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BotConnection {
    Connecting,
    Connected,
    /// It was lost, and is tried again.
    Offline {
        message: String,
    },
    /// Discord refused the bot or its app went to a team, which lasts until
    /// the bot is added again.
    Refused {
        message: String,
    },
    /// A kind a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A Discord server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotServer {
    pub id: String,
    pub name: String,
}

impl BotServer {
    /// Builds it from each of its fields.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
        }
    }
}

/// A channel the bot answers in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannel {
    pub id: String,
    pub name: String,
    pub server: BotServer,
    /// The channel's own folder on the daemon's machine.
    pub folder: PathBuf,
    /// Absent on older daemons: approval is required and cannot be changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_approval: Option<BotApprovalSetting>,
    /// Whether the owner confirms what the private chat posts here. Absent on
    /// older daemons: confirmation is required and cannot be changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_approval: Option<BotApprovalSetting>,
    /// The mode that new work asked for here by the bot's owner runs in.
    /// Anyone else's runs in it or in `auto`, whichever is stricter. Absent
    /// on older daemons: it is `auto` and cannot be changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_mode: Option<PermissionMode>,
    /// Whether the bot may run commands here, in a sandbox. Absent on older
    /// daemons: it may not, and that cannot be changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_access: Option<bool>,
    /// Whether the bot may use the web here. Absent on older daemons: it may
    /// not, and that cannot be changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_access: Option<bool>,
    /// Who has a level here, the owner first.
    pub accounts: Vec<BotAccount>,
    /// The other folders the bot may read for this channel.
    pub can_read: Vec<BotFolder>,
    /// Discord no longer shows it to the bot: it was deleted, or the bot
    /// lost its access.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
    /// The permission the bot needs there and doesn't have, as Discord calls
    /// it. Until it can read the channel's history, the @s wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lacks: Option<String>,
    /// The session that answers here now; absent until someone first @s the
    /// bot or it is opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
}

impl BotChannel {
    /// A channel there, with no accounts or folders to read, until those
    /// are set.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        server: BotServer,
        folder: PathBuf,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            server,
            folder,
            work_approval: None,
            post_approval: None,
            default_mode: None,
            shell_access: None,
            web_access: None,
            accounts: Vec::new(),
            can_read: Vec::new(),
            missing: false,
            lacks: None,
            session: None,
        }
    }
}

/// A Discord account, in one channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotAccount {
    pub id: String,
    /// Its name, which another account may share.
    pub name: String,
    /// It is a bot's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bot: bool,
    /// It owns the bot, so its level is always [`BotLevel::Work`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owner: bool,
    pub level: BotLevel,
}

impl BotAccount {
    /// A person who doesn't own the bot, until those are set.
    pub fn new(id: impl Into<String>, name: impl Into<String>, level: BotLevel) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            bot: false,
            owner: false,
            level,
        }
    }
}

/// What an account may do in a channel. Protocol minors may add levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BotLevel {
    /// The bot ignores it.
    None,
    /// It gets answers.
    Ask,
    /// It gets answers, and may ask for work, which a person approves.
    Work,
    /// A level a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A folder the bot may read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotFolder {
    /// Its path, on `machine` if there is one.
    pub path: PathBuf,
    /// The linked machine it is on, by the name it had last. Absent for one
    /// on the daemon's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<DaemonIdentity>,
    /// The name of the lead whose folder it is, if it is one's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
}

impl BotFolder {
    /// One on the daemon's own machine.
    pub fn new(path: PathBuf, lead: Option<String>) -> Self {
        Self {
            path,
            machine: None,
            lead,
        }
    }

    /// The same path on the linked machine `machine`.
    pub fn on(mut self, machine: DaemonIdentity) -> Self {
        self.machine = Some(machine);
        self
    }
}

/// Params of [`BOT_GET`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotGetParams {}

/// Params of [`BOT_ADD`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotAddParams {
    /// Permit creation even when the machine already has a bot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub additional: bool,
    pub name: String,
    /// Required even with a look, for older daemons. Send [`BotLook::face`].
    ///
    /// NEXT_MAJOR(rho-protocol): accept either a face or a look when adding a bot.
    pub face: BotFace,
    /// Requires [`super::DaemonFeature::BotLook`]. When present, the daemon
    /// derives the face from [`BotLook::face`] instead of using `face`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bot_look::requested"
    )]
    pub look: Option<BotLook>,
    /// PNG of `look` for an empty Discord profile at sign-in. Requires
    /// `look` and [`super::DaemonFeature::BotDiscordPicture`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<BotPicture>,
}

impl BotAddParams {
    /// Requires [`super::DaemonFeature::MultipleBots`].
    pub fn additional(mut self) -> Self {
        self.additional = true;
        self
    }

    /// Adds a bot with a face alone.
    pub fn new(name: impl Into<String>, face: BotFace) -> Self {
        Self {
            name: name.into(),
            face,
            look: None,
            picture: None,
            additional: false,
        }
    }
}

/// Params of [`BOT_SET`]: what is absent stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotSetParams {
    /// Requires [`super::DaemonFeature::MultipleBots`]. Omit only for legacy requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A face alone clears the look. Omit both to keep the current drawing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<BotFace>,
    /// Requires [`super::DaemonFeature::BotLook`]. Replaces the look and
    /// sets the face to [`BotLook::face`], overriding any supplied `face`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bot_look::requested"
    )]
    pub look: Option<BotLook>,
    /// PNG of `look`. Requires `look` and [`super::DaemonFeature::BotDiscordPicture`].
    /// A new look without a picture discards the previous PNG.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<BotPicture>,
    /// Replace even a picture uploaded at Discord. Requires `picture`.
    /// Saving a look without this cancels a waiting upload. Renaming alone does not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_discord: bool,
    /// Where to put it among the bots ([`Bot::place`]). Requires
    /// [`super::DaemonFeature::CustomOrder`]: an earlier daemon ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<super::Place>,
}

impl BotSetParams {
    /// Puts the bot at `place` among the bots.
    pub fn at_place(place: super::Place) -> Self {
        Self {
            place: Some(place),
            ..Self::default()
        }
    }

    /// Target exactly this bot on the connected machine.
    pub fn for_bot(mut self, id: BotId) -> Self {
        self.bot_id = Some(id);
        self
    }

    /// Sets its name, its face or both.
    pub fn new(name: Option<String>, face: Option<BotFace>) -> Self {
        Self {
            name,
            face,
            ..Self::default()
        }
    }
}

/// Result of [`BOT_SET`], once the bot has what was set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotSetResponse {
    /// Why Discord didn't take the new face as the bot's picture there, for
    /// the person. Only this answer tells of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discord_picture_failed: Option<String>,
}

impl BotSetResponse {
    /// Builds it from each of its fields.
    pub fn new(discord_picture_failed: Option<String>) -> Self {
        Self {
            discord_picture_failed,
        }
    }
}

/// Params of [`BOT_OPEN`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotOpenParams {
    /// Requires [`super::DaemonFeature::MultipleBots`]. Omit only for legacy requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
}

impl BotOpenParams {
    /// Target exactly this bot on the connected machine.
    pub fn for_bot(mut self, id: BotId) -> Self {
        self.bot_id = Some(id);
        self
    }
}

/// Result of [`BOT_OPEN`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotOpenResponse {
    pub session: SessionId,
    /// The folder the session works in, an absolute path. A session that has
    /// saved nothing yet is in no list that would tell it.
    pub folder: PathBuf,
}

impl BotOpenResponse {
    /// Builds it from each of its fields.
    pub fn new(session: SessionId, folder: PathBuf) -> Self {
        Self { session, folder }
    }
}

/// Params of [`BOT_DISCORD_ADD`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotDiscordAddParams {
    /// Create only on an empty machine. Mutually exclusive with `bot_id`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub create_only: bool,
    /// Requires [`super::DaemonFeature::MultipleBots`]. Omit only for legacy requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// The bot's token, which the daemon keeps in its credential store and
    /// never returns.
    pub token: SecretValue,
}

impl BotDiscordAddParams {
    /// Refuse if another client added a bot while the token was being entered.
    /// Requires [`super::DaemonFeature::MultipleBots`].
    pub fn create_only(mut self) -> Self {
        self.create_only = true;
        self
    }

    /// Target exactly this bot on the connected machine.
    pub fn for_bot(mut self, id: BotId) -> Self {
        self.bot_id = Some(id);
        self
    }

    /// Builds it from each of its fields.
    pub fn new(token: SecretValue) -> Self {
        Self {
            bot_id: None,
            create_only: false,
            token,
        }
    }
}

/// The bot, or a part of it that can be deleted by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BotPart {
    /// As [`BOT_REMOVE`] deletes it.
    Whole,
    /// As [`BOT_DISCORD_REMOVE`] deletes it.
    Discord,
    /// As [`BOT_CHANNEL_REMOVE`] deletes it.
    Channel { channel: String },
}

/// Params of [`BOT_REMOVAL`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotRemovalParams {
    /// Requires [`super::DaemonFeature::MultipleBots`]. Omit only for legacy requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    pub part: BotPart,
}

impl BotRemovalParams {
    /// Target exactly this bot on the connected machine.
    pub fn for_bot(mut self, id: BotId) -> Self {
        self.bot_id = Some(id);
        self
    }

    /// Builds it from each of its fields.
    pub fn new(part: BotPart) -> Self {
        Self { bot_id: None, part }
    }
}

/// What deleting a [`BotPart`] would delete: the result of [`BOT_REMOVAL`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotRemoval {
    /// Its private chat.
    pub chat: bool,
    /// How many conversations in channels, earlier ones included.
    pub channel_conversations: u64,
    /// Its `MEMORY.md`.
    pub memory: bool,
    /// Its Discord token.
    pub token: bool,
    /// Some of the files in the folder that goes which Rho didn't put there,
    /// by their path in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// How many such files there are.
    pub file_count: u64,
}

impl BotRemoval {
    /// Builds it from each of its fields.
    pub fn new(
        chat: bool,
        channel_conversations: u64,
        memory: bool,
        token: bool,
        files: Vec<String>,
        file_count: u64,
    ) -> Self {
        Self {
            chat,
            channel_conversations,
            memory,
            token,
            files,
            file_count,
        }
    }
}

/// Params of [`BOT_DISCORD_REMOVE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotDiscordRemoveParams {
    /// Requires [`super::DaemonFeature::MultipleBots`]. Omit only for legacy requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
}

impl BotDiscordRemoveParams {
    /// Target exactly this bot on the connected machine.
    pub fn for_bot(mut self, id: BotId) -> Self {
        self.bot_id = Some(id);
        self
    }
}

/// Params of [`BOT_REMOVE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotRemoveParams {
    /// Requires [`super::DaemonFeature::MultipleBots`]. Omit only for legacy requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
}

impl BotRemoveParams {
    /// Target exactly this bot on the connected machine.
    pub fn for_bot(mut self, id: BotId) -> Self {
        self.bot_id = Some(id);
        self
    }
}

/// Empty result of bot removals, channel additions and access changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChangeResponse {}

/// Params of [`BOT_CHANNELS`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelsParams {
    /// Requires [`super::DaemonFeature::MultipleBots`]. Omit only for legacy requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
}

impl BotChannelsParams {
    /// Target exactly this bot on the connected machine.
    pub fn for_bot(mut self, id: BotId) -> Self {
        self.bot_id = Some(id);
        self
    }
}

/// Result of [`BOT_CHANNELS`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelsResponse {
    /// By server and name, those already added too.
    pub channels: Vec<BotVisibleChannel>,
}

impl BotChannelsResponse {
    /// Builds it from each of its fields.
    pub fn new(channels: Vec<BotVisibleChannel>) -> Self {
        Self { channels }
    }
}

/// A channel the bot can see.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotVisibleChannel {
    pub id: String,
    pub name: String,
    pub server: BotServer,
}

impl BotVisibleChannel {
    /// Builds it from each of its fields.
    pub fn new(id: impl Into<String>, name: impl Into<String>, server: BotServer) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            server,
        }
    }
}

/// Params of [`BOT_CHANNEL_ADD`], [`BOT_CHANNEL_OPEN`],
/// [`BOT_CHANNEL_REMOVE`] and [`BOT_CHANNEL_WRITERS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelParams {
    /// Requires [`super::DaemonFeature::MultipleBots`]. Omit only for legacy requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// The channel's id.
    pub channel: String,
}

impl BotChannelParams {
    /// Target exactly this bot on the connected machine.
    pub fn for_bot(mut self, id: BotId) -> Self {
        self.bot_id = Some(id);
        self
    }

    /// Builds it from each of its fields.
    pub fn new(channel: impl Into<String>) -> Self {
        Self {
            bot_id: None,
            channel: channel.into(),
        }
    }
}

/// Result of [`BOT_CHANNEL_OPEN`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelOpenResponse {
    pub session: SessionId,
}

impl BotChannelOpenResponse {
    /// Builds it from each of its fields.
    pub fn new(session: SessionId) -> Self {
        Self { session }
    }
}

/// Result of [`BOT_CHANNEL_WRITERS`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelWritersResponse {
    /// Those with a level first, then the others by name.
    pub accounts: Vec<BotAccount>,
}

impl BotChannelWritersResponse {
    /// Builds it from each of its fields.
    pub fn new(accounts: Vec<BotAccount>) -> Self {
        Self { accounts }
    }
}

/// Params of [`BOT_CHANNEL_LEVEL`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelLevelParams {
    /// Requires [`super::DaemonFeature::MultipleBots`]. Omit only for legacy requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// The channel's id.
    pub channel: String,
    /// The account's id.
    pub account: String,
    /// Its level from now on; [`BotLevel::None`] takes it off the list. The
    /// owner's can't be changed.
    pub level: BotLevel,
}

impl BotChannelLevelParams {
    /// Target exactly this bot on the connected machine.
    pub fn for_bot(mut self, id: BotId) -> Self {
        self.bot_id = Some(id);
        self
    }

    /// Builds it from each of its fields.
    pub fn new(channel: impl Into<String>, account: impl Into<String>, level: BotLevel) -> Self {
        Self {
            bot_id: None,
            channel: channel.into(),
            account: account.into(),
            level,
        }
    }
}

/// Params of [`BOT_CHANNEL_LEAD`]. Only the owner may see the destination.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BotChannelLeadParams {
    Status {
        bot_id: BotId,
        channel: String,
    },
    Set {
        bot_id: BotId,
        channel: String,
        session: SessionId,
    },
    Remove {
        bot_id: BotId,
        channel: String,
    },
}

/// The designated lead after [`BOT_CHANNEL_LEAD`], if any.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelLeadResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
}

impl BotChannelLeadResponse {
    pub fn new(session: Option<SessionId>) -> Self {
        Self { session }
    }
}

/// Params of [`BOT_CHANNEL_CAN_READ`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelCanReadParams {
    /// Requires [`super::DaemonFeature::MultipleBots`]. Omit only for legacy requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// The channel's id.
    pub channel: String,
    /// An absolute path. A folder of Rho's own is refused, except a lead's.
    /// On a linked `machine` it may also start with `~`, its home there.
    pub path: PathBuf,
    /// The linked machine the folder is on, which has to name
    /// [`super::DaemonFeature::LinkedBot`]. Absent for the daemon's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<DaemonId>,
    /// Whether the bot may read it from now on.
    pub allowed: bool,
}

impl BotChannelCanReadParams {
    /// Target exactly this bot on the connected machine.
    pub fn for_bot(mut self, id: BotId) -> Self {
        self.bot_id = Some(id);
        self
    }

    /// For a folder on the daemon's own machine.
    pub fn new(channel: impl Into<String>, path: PathBuf, allowed: bool) -> Self {
        Self {
            bot_id: None,
            channel: channel.into(),
            path,
            machine: None,
            allowed,
        }
    }

    /// For `path` on the linked machine `machine`.
    pub fn on(mut self, machine: DaemonId) -> Self {
        self.machine = Some(machine);
        self
    }
}
