//! Who wrote a user message the person did not: another session, through
//! session control, or rho itself. Session control names the sender on its
//! prompt ([`SessionPromptQuery::from`]) and steer
//! ([`super::SessionSteerQuery::from`]), and the daemon sends the origin
//! beside the message's event ([`super::SessionEventEnvelope::origin`],
//! [`super::HistoryEvent::origin`]), so a client can show such a message as
//! what it is rather than as the person's own.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{SessionId, SessionPromptParams};

/// Who wrote a user message, when the person did not. A message without
/// one is the person's, or comes from a daemon that does not name
/// [`super::DaemonFeature::MessageOrigins`]. Protocol minors may add kinds,
/// and fields to each kind: build one with [`Self::session`],
/// [`Self::discord`], [`Self::approved_work`] or [`Self::rho`], and match a
/// kind with `..`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum MessageOrigin {
    /// Another session sent it with session control's prompt or steer.
    #[non_exhaustive]
    Session {
        id: SessionId,
        /// The sending session's title as it was when it sent the message;
        /// later renames leave it. Absent while that session had none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// The sending session's whole address, when another machine's
        /// session sent it; `id` is then its id on that machine, and no
        /// session of this daemon's.
        ///
        /// NEXT_MAJOR(rho-protocol): name the sender of MessageOrigin::Session by a SessionAddress and remove address and machine.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        // Boxed, as `machine` is, so the remote sender's names cost the
        // events of every other message a pointer each.
        address: Option<Box<super::SessionAddress>>,
        /// What this machine called the sending session's machine when it
        /// sent the message, beside `address`; later renames leave it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<Box<str>>,
    },
    /// Rho wrote it, for the reason `notice` names.
    #[non_exhaustive]
    Rho { notice: RhoNotice },
    /// Someone wrote it on Discord, to the bot in a channel, or had the bot
    /// ask for the work it is. The message's text is what the model gets,
    /// with notes for it: show `messages`.
    #[non_exhaustive]
    Discord {
        /// The account's id.
        account: String,
        /// The account's name as it was then, which another may share.
        name: String,
        /// The channel's name as it was then.
        channel: String,
        /// What was written there since the session last read it, the oldest
        /// first and the account's own message last. Of the bot's account it
        /// has only what Rho itself said there, such as that work is over:
        /// what the session sent is in its `message_channel` calls. For
        /// display alone.
        messages: Vec<DiscordMessage>,
        /// Whether older ones were left out, for being too much to read.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        older_left_out: bool,
        /// Whether it is the first message of work the account asked for and
        /// the person approved ([`super::BotAction::StartWork`]). `messages`
        /// then has one, the task, which the bot wrote.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        approved: bool,
    },
    /// A kind a newer daemon sends that this crate does not know; daemons
    /// never send it. The person did not write the message: show it as not
    /// theirs, naming no sender.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl MessageOrigin {
    /// Session `id` sent the message, titled `title` then, if it had one.
    pub fn session(id: SessionId, title: Option<String>) -> Self {
        Self::Session {
            id,
            title,
            address: None,
            machine: None,
        }
    }

    /// Session `address`, of the machine this one calls `machine`, sent
    /// the message.
    pub fn remote_session(address: super::SessionAddress, machine: impl Into<String>) -> Self {
        Self::Session {
            id: address.session.clone(),
            title: None,
            address: Some(Box::new(address)),
            machine: Some(machine.into().into_boxed_str()),
        }
    }

    /// The Discord account `account`, named `name` then, wrote the message
    /// in `channel`: the last of `messages`.
    pub fn discord(
        account: impl Into<String>,
        name: impl Into<String>,
        channel: impl Into<String>,
        messages: Vec<DiscordMessage>,
        older_left_out: bool,
    ) -> Self {
        Self::Discord {
            account: account.into(),
            name: name.into(),
            channel: channel.into(),
            messages,
            older_left_out,
            approved: false,
        }
    }

    /// The person approved the `task` the bot wrote for `asker`, and the
    /// message starts the work.
    pub fn approved_work(asker: super::BotAsker, task: DiscordMessage) -> Self {
        Self::Discord {
            account: asker.id,
            name: asker.name,
            channel: asker.channel.name,
            messages: vec![task],
            older_left_out: false,
            approved: true,
        }
    }

    /// Rho wrote the message, for the reason `notice` names.
    pub fn rho(notice: RhoNotice) -> Self {
        Self::Rho { notice }
    }
}

/// A message someone wrote on Discord, as people see it there: it @s
/// accounts by name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DiscordMessage {
    /// The name of whoever wrote it, as it was then.
    pub name: String,
    pub text: String,
    /// Whether a bot wrote it, or a webhook, which takes any name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bot: bool,
    /// Whether the bot's owner wrote it, by account, as names can be shared.
    /// For display alone: it grants nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owner: bool,
    /// The writer's global Discord CDN picture, also a fallback if the server picture fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    /// The writer's picture for this server. Validate both URLs before fetching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_avatar_url: Option<String>,
}

impl DiscordMessage {
    pub fn new(name: impl Into<String>, text: impl Into<String>, bot: bool) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
            bot,
            owner: false,
            avatar_url: None,
            member_avatar_url: None,
        }
    }
}

/// Why rho wrote a user message. Protocol minors may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RhoNotice {
    /// It continues a turn a daemon restart cut short.
    Restart,
    /// It tells the session, in a turn of its own, of something that
    /// happened outside its turns, such as a subagent's result.
    Notification,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it. Rho still wrote the message: show it as rho's.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What [`super::SESSION_PROMPT`]'s params carry: [`SessionPromptParams`],
/// flat, and what that struct cannot take in a protocol minor. A client
/// that sends only [`SessionPromptParams`] prompts as the person; one that
/// sends this type asks with [`super::SessionPromptQueried`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): fold SessionPromptQuery::from into PromptAuthor as Session { id }, add unattended to SessionPromptParams and remove SessionPromptQuery, SessionPromptQueried and Service::answer_prompt_query.
///
/// `SessionPromptParams` has only public fields and is not
/// `#[non_exhaustive]`, so a field is a major change. Until then the schema
/// publishes [`super::SESSION_PROMPT`]'s params as this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionPromptQuery {
    #[serde(skip)]
    pub(crate) frontend: bool,
    #[serde(skip)]
    pub(crate) role: Option<super::ClientRole>,
    #[serde(flatten)]
    pub params: SessionPromptParams,
    /// The session whose turn sends the prompt, as session control names
    /// it. `params.author` still decides whether the daemon saves and shows
    /// the prompt as a user message; `from` decides whose message it is.
    /// The daemon saves it with the message, marks the message with it
    /// ([`super::SessionEventEnvelope::origin`]), and tells the model which
    /// session wrote the message. It takes it as said, as it takes
    /// [`super::SessionNewParams::parent`], so nothing it grants rests on
    /// it. A prompt from [`super::PromptAuthor::Client`] saves no message,
    /// and a daemon that does not name
    /// [`super::DaemonFeature::MessageOrigins`] ignores `from`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<SessionId>,
    /// The session on another machine whose turn sends the prompt, as
    /// session control names it when it reaches a linked machine. The
    /// daemon takes it only from the linked machine it names
    /// ([`crate::Caller::bridge_peer`]), refusing one that names another
    /// machine with [`crate::ErrorCode::InvalidParams`], and only from
    /// such a machine: anyone else's is ignored. It then names the
    /// message's sender as `from` does, with
    /// [`MessageOrigin::Session::address`], and the turn owes that session
    /// the notice of its end. A daemon that does not name
    /// [`super::DaemonFeature::Mesh`] ignores it.
    ///
    /// NEXT_MAJOR(rho-protocol): make SessionPromptQuery::from a SessionAddress and remove from_address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_address: Option<super::SessionAddress>,
    /// Keep the prompt when the session has a turn under way, instead of
    /// refusing it with [`crate::ErrorCode::SessionBusy`]: the daemon saves
    /// it in the session's queue ([`super::SessionQueue`]) before it
    /// answers, with [`super::SessionPromptResponse::queued`] set. In a
    /// session with no turn under way, nor a setting still to apply, its
    /// turn starts at once. A daemon that does not name
    /// [`super::DaemonFeature::PromptQueue`] ignores it.
    ///
    /// A prompt that starts with a [`super::CommandKind::Slash`] command the
    /// session lists ([`super::SessionOptions::commands`]) is never kept:
    /// while a turn is under way it is refused with `SessionBusy` all the
    /// same. Keep its text, and say that it can run once the turn ends.
    ///
    /// [`Self::steer`] says what a major makes of both.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queue: bool,
    /// Have the turn under way read the prompt at its next model request, as
    /// a [`super::SESSION_STEER`] is, instead of leaving it for a turn of its
    /// own. Only with [`Self::queue`]. For agents this requires
    /// [`super::DaemonFeature::AgentPromptSteers`] and saves the prompt
    /// before opening even an idle session. The message is in
    /// the session's queue ([`super::QueuedMessage::steer`]) until the turn
    /// read it, which shows as a user message with a steer id. A turn that
    /// ends without reading it leaves it in the queue, before the messages
    /// sent without this. So does a session that takes no steers, or a prompt
    /// with a [`super::ContentBlock::Context`] block. A daemon that does not
    /// name [`super::DaemonFeature::PromptSteers`] ignores it.
    ///
    /// NEXT_MAJOR(rho-protocol): replace SessionPromptQuery::queue and SessionPromptQuery::steer with one enum in SessionPromptParams that says what a busy session does with the prompt.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub steer: bool,
    /// As [`super::SessionNewParams::unattended`], for a session this prompt
    /// reopens. One that is loaded runs as it is, and one another session
    /// prompts follows that session instead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unattended: bool,
    /// The work this prompt starts, which the person approved on the linked
    /// machine that sends it, where their bot is: the message is marked
    /// [`MessageOrigin::approved_work`]. It gives no right. The daemon writes
    /// the message itself, from this alone: the prompt's `content` is not
    /// read. It takes it only from a linked machine, as the first prompt of a
    /// session that machine started, and without [`Self::from_address`]: the turn owes no notice, as that
    /// machine follows the session. Anyone else's is ignored, as by a daemon
    /// that does not name [`super::DaemonFeature::LinkedBot`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_bot: Option<Box<super::BotWorkFor>>,
    /// What the person replied or reacted to in a bot’s private chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<Box<super::PromptAbout>>,
}

impl SessionPromptQuery {
    /// True only on the server for a prompt received from a frontend with answer authority. Never read from the wire.
    pub fn from_frontend(&self) -> bool {
        self.frontend
    }

    /// Whether a person's client sent the prompt, one of role
    /// [`super::ClientRole::Frontend`] whatever it may answer, and names no
    /// session as its sender. Known on the server alone, never read from
    /// the wire. An agent's own `rho` command says so too: its
    /// `environment` carries the grant that tells it apart.
    pub fn from_person(&self) -> bool {
        self.role == Some(super::ClientRole::Frontend)
            && self.from.is_none()
            && self.from_address.is_none()
    }

    /// `params`, naming no session as their sender.
    pub fn new(params: SessionPromptParams) -> Self {
        Self {
            params,
            from: None,
            from_address: None,
            queue: false,
            steer: false,
            unattended: false,
            for_bot: None,
            about: None,
            frontend: false,
            role: None,
        }
    }

    /// Send only to a daemon naming [`super::DaemonFeature::PromptAbout`].
    /// For a reaction the daemon supplies the text, ignoring `content`.
    #[must_use]
    pub fn about(mut self, about: super::PromptAbout) -> Self {
        self.about = Some(Box::new(about));
        self
    }

    /// The prompt, kept while the session has a turn under way
    /// ([`Self::queue`]).
    #[must_use]
    pub fn queued(self) -> Self {
        Self {
            queue: true,
            ..self
        }
    }

    /// The prompt, kept while the session has a turn under way, which reads
    /// it as soon as it can ([`Self::steer`]).
    #[must_use]
    pub fn steering(self) -> Self {
        Self {
            steer: true,
            ..self.queued()
        }
    }

    /// The prompt, from a client that shows no warning
    /// ([`Self::unattended`]).
    #[must_use]
    pub fn unattended(self) -> Self {
        Self {
            unattended: true,
            ..self
        }
    }

    /// The prompt, sent by `from`, a session of another machine
    /// ([`Self::from_address`]).
    #[must_use]
    pub fn sent_from(self, from: super::SessionAddress) -> Self {
        Self {
            from_address: Some(from),
            ..self
        }
    }

    /// The prompt, which starts `work` of the sender's bot ([`Self::for_bot`]).
    #[must_use]
    pub fn for_bot(self, work: super::BotWorkFor) -> Self {
        Self {
            for_bot: Some(Box::new(work)),
            ..self
        }
    }

    /// The prompt, sent by session `from` ([`Self::from`]).
    pub fn sent_by(self, from: SessionId) -> Self {
        Self {
            from: Some(from),
            ..self
        }
    }
}

impl From<SessionPromptParams> for SessionPromptQuery {
    fn from(params: SessionPromptParams) -> Self {
        Self::new(params)
    }
}
