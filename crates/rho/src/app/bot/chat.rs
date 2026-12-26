//! The bot's private chat with the machine's person: a session like any
//! other of theirs, but that they see what the bot sends with
//! `message_channel`, as people in a channel do. It posts nowhere.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_sdk::SessionId;
use rho_tools::SeenFiles;

use super::{
    ids::ChannelId,
    memory, prompts,
    reminder::Reminder,
    service::{Bots, Refused},
    session::{Asker, ChannelSession},
};
use crate::{
    agent::PromptPolicy,
    paths::BotPlace,
    prompt::{HostPrompt, HostPromptMode},
};

/// A session of the bot, by where it talks.
#[derive(Clone)]
pub(crate) enum BotSession {
    Chat(ChatSession),
    Channel(ChannelSession),
}

impl BotSession {
    pub(crate) fn owner(&self) -> &Bots {
        match self {
            Self::Chat(chat) => &chat.0.bots,
            Self::Channel(channel) => channel.bots(),
        }
    }

    /// The session, if it answers in a channel, which limits it.
    pub(crate) fn channel(&self) -> Option<&ChannelSession> {
        match self {
            Self::Channel(channel) => Some(channel),
            Self::Chat(_) => None,
        }
    }

    /// What the agent `bot`, whose own text is `prompt`, is told here.
    pub(crate) fn agent_prompt(&self, prompt: PromptPolicy) -> PromptPolicy {
        match self {
            // It is an agent like its person's others, and theirs for the
            // bot is written for channels.
            Self::Chat(_) => PromptPolicy::Extend(String::new()),
            Self::Channel(_) => prompt.alone(),
        }
    }

    /// Whether it is the bot's still, whose place another may have by now.
    pub(crate) fn is_current(&self) -> bool {
        match self {
            Self::Chat(chat) => chat.is_current(),
            Self::Channel(channel) => channel.is_current(),
        }
    }

    /// A turn that `asker` asked for begins.
    pub(crate) fn turn_began(&self, asker: Asker) {
        match self {
            Self::Chat(chat) => *chat.turn() = Turn::default(),
            Self::Channel(channel) => channel.turn_began(asker),
        }
    }

    /// What reminds the model, once in a turn that is about to end, that
    /// nobody has its answer yet.
    pub(crate) fn reminder(&self) -> Option<String> {
        match self {
            Self::Chat(chat) => chat.reminder(),
            Self::Channel(channel) => channel.reminder(),
        }
    }

    /// Whether the turn did something its people see, so that a model with no
    /// more to say may just end it.
    pub(crate) fn may_end(&self) -> bool {
        match self {
            Self::Chat(chat) => chat.turn().answered,
            Self::Channel(channel) => channel.may_end(),
        }
    }

    /// What its turns are told of the place, as it is now. What it is told of
    /// files, its agent has `seen`.
    pub(crate) fn host_prompt(&self, seen: &SeenFiles) -> HostPrompt {
        match self {
            Self::Chat(chat) => chat.host_prompt(seen),
            Self::Channel(channel) => channel.host_prompt(seen),
        }
    }
}

/// The private chat's session, as its tool and turns see it. Clones share
/// it.
#[derive(Clone)]
pub(crate) struct ChatSession(Arc<Inner>);

struct Inner {
    bots: Bots,
    session: SessionId,
    turn: Mutex<Turn>,
}

/// The turn under way, or the last one.
#[derive(Default)]
struct Turn {
    /// Whether it sent a message.
    answered: bool,
    reminder: Reminder,
}

impl Bots {
    /// `session` as the private chat's.
    pub(super) fn chat_session(&self, session: &SessionId) -> ChatSession {
        ChatSession(Arc::new(Inner {
            bots: self.clone(),
            session: session.clone(),
            turn: Mutex::default(),
        }))
    }

    /// The folder the private chat works in.
    pub(crate) fn chat_folder(&self) -> PathBuf {
        self.root().folder(&self.0.rho_home)
    }

    /// The session of the private chat, once it was opened.
    pub(crate) fn chat(&self) -> Result<Option<String>, Refused> {
        self.readable()?;
        let state = self.state();
        let bot = state.record.bot.as_ref().ok_or(Refused::NoBot)?;
        Ok(bot.chat.clone())
    }

    /// Whether `session` is the private chat's.
    pub(crate) fn is_chat(&self, session: &SessionId) -> bool {
        matches!(self.chat(), Ok(Some(chat)) if chat == session.as_str())
    }

    /// `session` is the private chat's from now on.
    pub(crate) fn set_chat(&self, session: &SessionId) -> Result<(), Refused> {
        self.change(|record, _| {
            let bot = record.bot.as_mut().ok_or(Refused::NoBot)?;
            bot.chat = Some(session.as_str().to_owned());
            Ok(())
        })
    }

    /// `session` was deleted: the place it talked in, if any, gets a new one.
    pub(crate) fn forget_session(&self, session: &SessionId) {
        let session = session.as_str();
        let forgotten = self.change(|record, _| {
            let Some(bot) = &mut record.bot else {
                return Ok(());
            };
            bot.chat.take_if(|chat| chat == session);
            let discord = bot.discord.iter_mut();
            for channel in discord.flat_map(|discord| discord.channels.values_mut()) {
                channel.talk.take_if(|talk| talk.session == session);
                channel.earlier.retain(|earlier| earlier != session);
            }
            Ok(())
        });
        if let Err(error) = forgotten {
            tracing::warn!(%error, "could not save that a session of the bot was deleted");
        }
    }

    /// The folder the session in `place` works in.
    pub(crate) fn folder_in(&self, place: BotPlace) -> PathBuf {
        match place {
            BotPlace::Chat => self.chat_folder(),
            BotPlace::Channel(channel) => self.folder(ChannelId(channel)),
        }
    }

    /// The session that talks in `place`; `None` where a new one is to.
    pub(crate) fn talks_in(&self, place: BotPlace) -> Result<Option<String>, Refused> {
        match place {
            BotPlace::Chat => self.chat(),
            BotPlace::Channel(channel) => self.session_of(ChannelId(channel)),
        }
    }

    /// `session` talks in `place` from now on.
    pub(crate) fn set_talks_in(&self, place: BotPlace, session: &SessionId) -> Result<(), Refused> {
        match place {
            BotPlace::Chat => self.set_chat(session),
            BotPlace::Channel(channel) => self.set_session(ChannelId(channel), session.as_str()),
        }
    }

    /// The title of the session in `place`.
    pub(crate) fn title_in(&self, place: BotPlace) -> Result<String, Refused> {
        match place {
            BotPlace::Chat => self.name(),
            BotPlace::Channel(channel) => Ok(format!("#{}", self.name_of(ChannelId(channel))?)),
        }
    }

    /// What the bot is called.
    pub(crate) fn name(&self) -> Result<String, Refused> {
        self.state().record.name().map(str::to_owned)
    }
}

impl ChatSession {
    pub(crate) fn take_exchanges(&self) -> Option<rho_sdk::model::Message> {
        self.0.bots.take_exchanges(&self.0.session)
    }

    fn turn(&self) -> MutexGuard<'_, Turn> {
        // Each field is only ever replaced whole.
        self.0.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_current(&self) -> bool {
        self.0.bots.is_chat(&self.0.session)
    }

    /// Sends `text`, which clients show as the call of the tool holds it.
    pub(crate) fn say(&self, text: &str) -> Result<(), String> {
        if text.trim().is_empty() {
            return Err("There is no text to send.".to_owned());
        }
        self.turn().answered = true;
        Ok(())
    }

    fn reminder(&self) -> Option<String> {
        let mut turn = self.turn();
        let owed = !turn.answered;
        let due = owed && turn.reminder.due(&self.0.bots.0.reminded.chat, "chat");
        due.then(|| {
            "[Rho] Nothing was sent yet, and your owner doesn't see what you write here. Answer with message_channel.".to_owned()
        })
    }

    fn host_prompt(&self, seen: &SeenFiles) -> HostPrompt {
        let bots = &self.0.bots;
        let memory = memory::read(&bots.chat_folder(), seen);
        let state = bots.state();
        let bot = state.record.bot.as_ref();
        HostPrompt {
            mode: HostPromptMode::Append,
            text: bot.map_or_else(String::new, |bot| {
                prompts::chat(&bot.name, bot.discord.as_ref(), &memory)
            }),
        }
    }
}

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
