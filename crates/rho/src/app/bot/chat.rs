//! The bot's Rho chat with the machine's person: a session like any
//! other of theirs, but that they see what the bot sends with
//! `message_channel`, as people in a channel do, and the surfaces it shows.
//! Only a direct turn can ask to post elsewhere.

use rho_gateways::discord::ids::ChannelId;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_sdk::{
    tool::{ToolContext, ToolInvocationSource},
    HostChoice, HostInputRequest, HostInputSource, HostQuestion, SelectionMode, SessionId,
};
use rho_tools::SeenFiles;

use super::{
    memory,
    outbound::Outbound,
    prompts,
    service::{Bots, Refused},
    session::{Asker, ChannelSession},
};
use crate::{
    app::prompt_content::PromptContext,
    paths::BotPlace,
    prompt::{HostPrompt, HostPromptMode},
};
use rho_other_agents::prompt_policy::PromptPolicy;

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
    /// nobody has its answer yet. It stays due until [`Self::reminded`].
    pub(crate) fn reminder(&self) -> Option<String> {
        match self {
            Self::Chat(chat) => chat.reminder(),
            Self::Channel(channel) => channel.reminder(),
        }
    }

    /// The model was given the [`Self::reminder`].
    pub(crate) fn reminded(&self) {
        match self {
            Self::Chat(chat) => chat.reminded(),
            Self::Channel(channel) => channel.reminded(),
        }
    }

    /// Whether a model with no more to say may just end the turn: in the chat
    /// always, as one that owes its owner something is reminded first, and in
    /// a channel once it did something people see.
    pub(crate) fn may_end(&self) -> bool {
        match self {
            Self::Chat(_) => true,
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
    /// Whether its owner wrote or acted in it, and it has since neither sent
    /// them a message, nor shown a surface, nor been reminded that it didn't:
    /// silence after that is its answer.
    owed: bool,
    /// Whether it sent its owner a message or showed them a surface.
    told: bool,
    /// Whether its owner did nothing since the reminder on its way was due.
    reminding: bool,
    proposal: Option<Box<dyn Fn() -> bool + Send + Sync>>,
    steered: bool,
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
    /// What a prompt of its owner is told first (see [`super::news`]).
    pub(crate) fn news(&self) -> PromptContext {
        self.0.bots.chat_news(&self.0.session)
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
        self.tell();
        Ok(())
    }

    /// The `ui` tool showed a surface, which clients show as they do a message.
    pub(crate) fn showed_surface(&self) {
        self.tell();
    }

    fn tell(&self) {
        let mut turn = self.turn();
        turn.owed = false;
        turn.told = true;
    }

    /// Whether the turn that ends told its owner anything. The next to end may
    /// never have begun here, as one cancelled while it waited.
    pub(crate) fn take_told(&self) -> bool {
        std::mem::take(&mut self.turn().told)
    }

    /// Only the daemon running a direct prompt holds the turn open. Neither
    /// the tool nor a pending confirmation keeps that authority alive.
    pub(crate) fn owner_turn(&self, active: impl Fn() -> bool + Send + Sync + 'static) -> Arc<()> {
        let turn = Arc::new(());
        let live = Arc::downgrade(&turn);
        self.turn().proposal = Some(Box::new(move || live.upgrade().is_some() && active()));
        turn
    }

    /// The owner has a part in the turn: they started it, wrote in it or acted
    /// on a surface. They are owed an answer from here on, whatever they had
    /// before.
    pub(crate) fn owner_joined(&self) {
        let mut turn = self.turn();
        turn.owed = true;
        turn.reminding = false;
    }

    /// The owner acts on a surface, which may change what they asked for as a
    /// steer does.
    pub(crate) fn acted_on(&self) {
        self.steered();
        self.owner_joined();
    }

    pub(crate) fn steered(&self) {
        self.turn().steered = true;
    }

    pub(crate) async fn send(
        &self,
        destination: &str,
        mentions: &[String],
        text: &str,
        context: &ToolContext,
    ) -> Result<String, String> {
        if context.invocation_source() != ToolInvocationSource::Model {
            return Err("Only the bot in a direct turn of this chat can propose a message.".into());
        }
        // Consume before the first await. Even a lost response must not lead
        // to a second attempt with a new nonce.
        let current =
            self.turn().proposal.take().ok_or(
                "Ask your owner here. Only one proposal is possible per direct owner prompt.",
            )?;
        let current = || {
            current()
                && !context.cancellation().is_cancelled()
                && !self.turn().steered
                && self.is_current()
        };
        if !current() {
            return Err(EXPIRED.into());
        }
        let post = self
            .0
            .bots
            .outbound(destination, mentions, text, &current)
            .await?;
        if post.needs_approval() {
            confirm(&post, context, &current).await?;
        }
        if !current() {
            return Err(EXPIRED.into());
        }
        post.send(current).await
    }

    fn reminder(&self) -> Option<String> {
        let mut turn = self.turn();
        turn.reminding = turn.owed;
        turn.owed.then(|| REMINDER.to_owned())
    }

    fn reminded(&self) {
        self.0.bots.0.reminded.count_chat();
        let mut turn = self.turn();
        // What they did while it was on its way is owed a word of its own.
        if std::mem::take(&mut turn.reminding) {
            turn.owed = false;
        }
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

/// Leaves it to the model whether an answer is needed.
pub(crate) const REMINDER: &str = "[Rho] You have sent your owner nothing since their last message. If they asked for or need something, send it with message_channel. If there is nothing to answer, such as after \"ok, thanks\", end the turn without a message.";

const EXPIRED: &str = "That turn ended. Do not retry.";

/// Asks the owner, and no agent, to send exactly `post`.
async fn confirm(
    post: &Outbound,
    context: &ToolContext,
    current: impl Fn() -> bool,
) -> Result<(), String> {
    let yes = uuid::Uuid::new_v4().to_string();
    let question = HostQuestion::new(
        "send",
        post.preview(),
        vec![
            HostChoice::new("no", "Do not send"),
            HostChoice::new(&yes, "Send this message now"),
        ],
        SelectionMode::One,
    )
    .map_err(|e| e.to_string())?;
    let request = HostInputRequest::questionnaire("Send outside this chat?", vec![question])
        .map_err(|e| e.to_string())?
        .user_only();
    if !current() {
        return Err(EXPIRED.into());
    }
    let response = context
        .request_host_input(request)
        .await
        .map_err(|_| "No owner confirmation. Nothing sent.")?;
    if response.source() != HostInputSource::User
        || response.answers().get("send").map(Vec::as_slice) != Some(std::slice::from_ref(&yes))
    {
        return Err("Not confirmed. Nothing sent.".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
