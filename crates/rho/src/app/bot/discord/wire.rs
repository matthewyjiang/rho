//! What Discord sends, as far as Rho reads it.

use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::super::ids::{AccountId, ApplicationId, ChannelId, MessageId, RoleId, ServerId};

/// A person's or a bot's account.
#[derive(Clone, Debug, Deserialize)]
pub(in crate::app::bot) struct User {
    pub(in crate::app::bot) id: AccountId,
    /// Unique among people, unlike the name they show.
    pub(in crate::app::bot) username: String,
    #[serde(default, deserialize_with = "avatar")]
    pub(in crate::app::bot) avatar: Option<String>,
    #[serde(default)]
    pub(in crate::app::bot) bot: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub(in crate::app::bot) struct Message {
    pub(in crate::app::bot) id: MessageId,
    pub(in crate::app::bot) author: User,
    #[serde(default, rename = "member", deserialize_with = "member_avatar")]
    pub(in crate::app::bot) member_avatar: Option<String>,
    #[serde(default)]
    pub(in crate::app::bot) content: String,
    #[serde(default)]
    pub(in crate::app::bot) mentions: Vec<User>,
    /// Set for one a webhook posted, whose `author` is no account.
    #[serde(default)]
    pub(in crate::app::bot) webhook_id: Option<String>,
    #[serde(rename = "type")]
    pub(in crate::app::bot) kind: u8,
    #[serde(default)]
    pub(in crate::app::bot) attachments: Vec<Attachment>,
    /// What it replies to, unless that was deleted.
    #[serde(default)]
    pub(in crate::app::bot) referenced_message: Option<Box<Message>>,
}

// A malformed optional picture must not drop the message. Discord uses
// 32 hex digits, with an a_ prefix for animated avatars.
fn avatar_hash(value: &Value) -> Option<String> {
    let hash = value.as_str()?;
    let digits = hash.strip_prefix("a_").unwrap_or(hash);
    (digits.len() == 32 && digits.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hash.to_owned())
}

fn avatar<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Ok(avatar_hash(&Value::deserialize(input)?))
}

fn member_avatar<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Ok(avatar_hash(&Value::deserialize(input)?["avatar"]))
}

/// A file with a message.
#[derive(Clone, Debug, Deserialize)]
pub(in crate::app::bot) struct Attachment {
    pub(in crate::app::bot) id: String,
    pub(in crate::app::bot) filename: String,
    pub(in crate::app::bot) size: u64,
    pub(in crate::app::bot) url: String,
    #[serde(default)]
    pub(in crate::app::bot) content_type: Option<String>,
}

impl Attachment {
    pub(in crate::app::bot) fn is_image(&self) -> bool {
        let kind = self.content_type.as_deref();
        kind.is_some_and(|kind| kind.starts_with("image/"))
    }
}

/// A channel or a thread.
#[derive(Clone, Debug, Deserialize)]
pub(in crate::app::bot) struct Channel {
    pub(in crate::app::bot) id: ChannelId,
    #[serde(rename = "type")]
    pub(in crate::app::bot) kind: u8,
    #[serde(default)]
    pub(in crate::app::bot) name: Option<String>,
    #[serde(default)]
    pub(in crate::app::bot) guild_id: Option<ServerId>,
    /// A thread's channel, or a channel's category.
    #[serde(default)]
    pub(in crate::app::bot) parent_id: Option<ChannelId>,
    #[serde(default)]
    pub(in crate::app::bot) last_message_id: Option<MessageId>,
    #[serde(default)]
    pub(in crate::app::bot) thread_metadata: Option<ThreadMetadata>,
}

#[derive(Clone, Debug, Deserialize)]
pub(in crate::app::bot) struct ThreadMetadata {
    /// When it was archived; RFC 3339.
    pub(in crate::app::bot) archive_timestamp: String,
}

impl Channel {
    /// A text or an announcement channel.
    pub(in crate::app::bot) fn is_text(&self) -> bool {
        matches!(self.kind, 0 | 5)
    }

    /// The channel this is a public thread of. Private ones aren't read.
    pub(in crate::app::bot) fn thread_of(&self) -> Option<ChannelId> {
        matches!(self.kind, 10 | 11)
            .then_some(self.parent_id)
            .flatten()
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(in crate::app::bot) struct Threads {
    pub(in crate::app::bot) threads: Vec<Channel>,
    #[serde(default)]
    pub(in crate::app::bot) has_more: bool,
}

/// A server the bot is on, as its connection hears of it.
#[derive(Clone, Debug, Deserialize)]
pub(in crate::app::bot) struct Guild {
    pub(in crate::app::bot) id: ServerId,
    /// Absent while the server is unavailable.
    #[serde(default)]
    pub(in crate::app::bot) name: Option<String>,
    #[serde(default)]
    pub(in crate::app::bot) roles: Vec<Role>,
    #[serde(default)]
    pub(in crate::app::bot) threads: Vec<Channel>,
}

impl Guild {
    /// The role Discord made for the bot `me`.
    pub(in crate::app::bot) fn role_of(&self, me: AccountId) -> Option<RoleId> {
        let is_mine = |role: &&Role| {
            role.tags
                .as_ref()
                .is_some_and(|tags| tags.bot_id == Some(me))
        };
        self.roles.iter().find(is_mine).map(|role| role.id)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(in crate::app::bot) struct Role {
    id: RoleId,
    #[serde(default)]
    tags: Option<RoleTags>,
}

#[derive(Clone, Debug, Deserialize)]
struct RoleTags {
    #[serde(default)]
    bot_id: Option<AccountId>,
}

/// The app a token is of.
#[derive(Clone, Debug, Deserialize)]
pub(in crate::app::bot) struct Application {
    pub(in crate::app::bot) id: ApplicationId,
    #[serde(default)]
    pub(in crate::app::bot) bot: Option<User>,
    #[serde(default)]
    pub(in crate::app::bot) owner: Option<User>,
    #[serde(default)]
    pub(in crate::app::bot) team: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    pub(in crate::app::bot) flags: u64,
}
