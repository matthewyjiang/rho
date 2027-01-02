//! The turns that answer the @s of the machine's bot (see `rho_bot`).
//! Each channel has one lasting session, in the channel's own folder, and
//! one turn at a time: a task for each channel where an @ waits starts them
//! in order and stays until none does.
//!
//! What such a session may do is the channel's to say, not its client's: it
//! opens with no tools but those the channel gives it (`Setup::confine`,
//! `ChannelSession`), in an environment that trusts no project. Nothing else
//! opens a session in that folder, and one whose place another took runs no
//! more turns.
//!
//! An asker hears back whatever happens: what a turn owes is saved as it
//! starts, so one that a stop or a crash cut short is owned up to by the
//! next daemon.

use rho_gateways::discord::ids::ChannelId;
use std::{collections::HashSet, sync::Arc, time::Duration};

use rho_protocol::{self as wire, ErrorCode, IdempotencyKey, PromptedBy, RpcError};
use rho_sdk::StopReason;
use tokio::task::{JoinError, JoinHandle, JoinSet};
use uuid::Uuid;

use super::{
    super::{
        jobs::{SessionJob, TurnEnd},
        wire::session_to_wire,
    },
    errors::stopping,
    grant::OpenWith,
    hold::Hold,
    new::Opener,
    prompt_keys::{KeyDigest, PromptMessage},
    queue::{busy, Message, Owner},
    reopen::parse_session,
    start::Entered,
    unattended::cannot_open,
    LoadedSession, Sessions, TurnTask,
};
use rho_bot::paths::BotPlace;
use rho_bot::{Ask, AskedTurn, Asker, Bots, NextTurn, OverWork, TurnWas};
use rho_sessions::{
    app::{
        prompt_content::Prompt,
        session_commands::{BuiltInCommand, CommandSet, Hosting},
        session_options::DAEMON_COMMANDS,
        unix_ms,
    },
    config::searches_x,
    hooks::Presence,
};

/// The first wait before a channel is tried again, doubled each time.
const MIN_PAUSE: Duration = Duration::from_secs(2);

/// The longest: what a person who mended it may be made to wait.
const MAX_PAUSE: Duration = Duration::from_secs(2 * 60);

/// How often Discord is told that the bot is writing, which it shows for
/// ten seconds.
const TYPING: Duration = Duration::from_secs(8);

/// The commands of a session that answers in a channel, for the person who
/// prompts it in Rho: those that start nothing with more rights.
const CHANNEL_COMMANDS: CommandSet = CommandSet {
    built_ins: &[BuiltInCommand::Compact, BuiltInCommand::Handoff],
    workflows: Hosting::Refused,
    agents: Hosting::Refused,
    sessions_label: "sessions that answer in a Discord channel",
};

impl LoadedSession {
    /// The commands the person's prompts may be.
    pub(super) fn commands(&self) -> CommandSet {
        match self.channel() {
            Some(_) => CHANNEL_COMMANDS,
            None => DAEMON_COMMANDS,
        }
    }

    /// Whether what waits in the channel this session answers came before
    /// `message`, which so runs after it.
    pub(super) fn bot_goes_before(&self, message: &Message) -> bool {
        let channel = self.channel();
        channel.is_some_and(|channel| channel.goes_before(message.sent_ms))
    }

    /// Refuses a model of `provider` to a session that answers in a channel,
    /// if it [`searches_x`]: before one is switched to, which may hand it the
    /// conversation, and before each turn, as a config or an agent can name
    /// one too.
    pub(super) fn check_channel_model(&self, provider: &str) -> Result<(), String> {
        if self.channel().is_some() && searches_x(provider) {
            return Err("A session that answers in a Discord channel can't run on xAI, whose models search X by themselves.".to_owned());
        }
        Ok(())
    }

    /// The turn's model stopped for `reason`, before another turn can begin.
    pub(super) fn channel_turn_stopped(&self, reason: StopReason) {
        if let (Some(channel), StopReason::EndTurn) = (self.channel(), reason) {
            channel.finished();
        }
    }
}

impl Sessions {
    /// Refuses what another session or a program sends to session `id`, open
    /// or not, if that answers in a channel, or did: what is said elsewhere
    /// must not get there.
    pub(super) fn check_channel_sender(
        &self,
        id: &wire::SessionId,
        sender: PromptedBy,
    ) -> Result<(), RpcError> {
        let named = |bot: &Bots| bot.has_session(id.as_str());
        // One of a channel that was removed is named no more.
        let id = parse_session(id)?;
        let loaded = || self.loaded().get(&id).cloned();
        let is_channels = self.bots.all().iter().any(named)
            || loaded().is_some_and(|session| session.channel().is_some());
        if sender == PromptedBy::Person || !is_channels {
            return Ok(());
        }
        Err(RpcError::new(
            ErrorCode::InvalidParams,
            "This session answers in a Discord channel. Only its owner can prompt it, in Rho.",
        ))
    }

    /// Refuses a `folder` of the bot to all but the bot, and any other to the
    /// bot, as where a link leads: only in the folder itself is a session
    /// held to what its place may.
    pub(super) fn check_bot_folder(
        &self,
        folder: &std::path::Path,
        opener: &Opener,
    ) -> Result<(), RpcError> {
        let place = rho_bot::paths::bot_address(folder, &self.rho_home);
        let refused = match (place, opener) {
            (Some(place), Opener::Bot(root, talks)) if place == (*root, *talks) => return Ok(()),
            (_, Opener::Bot(..)) => "The bot's folder is a link to another.",
            // It would lose its folder with the bot.
            (None, _) if rho_bot::paths::is_in_bot(folder, &self.rho_home) => {
                "That folder is in the bot's, which goes when the bot is deleted."
            }
            (None, _) => return Ok(()),
            (Some((_, BotPlace::Channel(_))), _) => {
                "That folder is a Discord channel's. `rho bot` opens its one session."
            }
            (Some((_, BotPlace::Chat)), _) => {
                "That folder is the bot's. `rho bot open` opens its one session."
            }
        };
        Err(RpcError::new(ErrorCode::InvalidParams, refused))
    }

    /// The session that answers in `channel`, for a person to read or
    /// prompt, started if there is none yet.
    pub(in crate::app::daemon_host) async fn open_bot_channel(
        &self,
        bot: &Bots,
        channel: ChannelId,
    ) -> Result<wire::SessionId, RpcError> {
        let place = BotPlace::from(channel);
        let session = self.bot_session(bot, place, Presence::NobodyThere).await?;
        Ok(session_to_wire(session.id.clone()))
    }

    /// Has each channel's session answer its @s, until the daemon starts
    /// stopping. What a turn under way then owes stays saved.
    pub(super) async fn answer_channels(self: &Arc<Self>, bot: &Bots) {
        bot.no_turn_runs();
        let mut tasks = JoinSet::new();
        let mut answered = HashSet::new();
        loop {
            let changed = bot.changed();
            tokio::pin!(changed);
            // Before the look, so no change after it is missed.
            for channel in bot.channels_to_answer() {
                if answered.insert(channel) {
                    tasks.spawn(Arc::clone(self).answer_channel(bot.clone(), channel));
                }
            }
            tokio::select! {
                () = self.stopping.cancelled() => return,
                () = changed => {}
                Some(done) = tasks.join_next() => match done {
                    Ok(channel) => drop(answered.remove(&channel)),
                    // Its channel is not tried again before Rho restarts.
                    Err(error) => {
                        tracing::error!(target: "rho_coding_agent::app::daemon_host::sessions::bot_turns", %error, "a bot channel's task panicked");
                        for channel in &answered {
                            self.look_at_queue_of(bot, *channel);
                        }
                    }
                },
            }
        }
    }

    /// Answers in `channel`, which it returns, until nothing waits there.
    async fn answer_channel(self: Arc<Self>, bot: Bots, channel: ChannelId) -> ChannelId {
        let mut pause = MIN_PAUSE;
        let mut attending = bot.attend(channel);
        loop {
            match self.answer_next(&bot, channel).await {
                Ok(true) => pause = MIN_PAUSE,
                Ok(false) => {
                    drop(attending);
                    self.look_at_queue_of(&bot, channel);
                    return channel;
                }
                Err(error) => {
                    // What was sent to its session doesn't wait for Discord.
                    drop(attending);
                    self.look_at_queue_of(&bot, channel);
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::bot_turns", %channel, %error, ?pause, "could not answer in a channel, which is tried again");
                    tokio::time::sleep(pause).await;
                    pause = (pause * 2).min(MAX_PAUSE);
                    attending = bot.attend(channel);
                }
            }
        }
    }

    /// Nothing in `channel` goes before the messages to its session any more.
    fn look_at_queue_of(&self, bot: &Bots, channel: ChannelId) {
        let session = bot.session_of(channel).ok().flatten();
        let id = session.and_then(|id| parse_session(&wire::SessionId::new(id)).ok());
        let session = id.and_then(|id| self.loaded().get(&id).cloned());
        if let Some(session) = session {
            session.look_at_queue();
        }
    }

    /// Says what is owed in `channel` and runs the turn of the next @, if
    /// one waits. Returns whether to look again.
    async fn answer_next(&self, bot: &Bots, channel: ChannelId) -> Result<bool, RpcError> {
        let place = BotPlace::from(channel);
        // First, as an @ over a limit gives Rho something to say.
        let next = bot.next_turn(channel)?;
        bot.say_owed(channel).await?;
        let Some(mut next) = next else {
            return Ok(false);
        };
        let asker = match &next {
            NextTurn::Ask(ask) => Asker::At(ask.clone()),
            NextTurn::Over(over) => Asker::At(over.ask.clone()),
            NextTurn::News(watch) => Asker::Watcher(watch.ask.clone()),
        };
        let session = match self.bot_session(bot, place, Presence::NobodyThere).await {
            Ok(session) => session,
            Err(error) if cannot_open(&error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::bot_turns", %channel, %error, "could not open a channel's session");
                next.give_up(bot, channel);
                return Ok(true);
            }
            Err(error) => return Err(error),
        };
        // Once a turn under way, or a compaction, let go of it.
        drop(session.engine.lock().await);
        let read = match &mut next {
            NextTurn::Over(over) => bot.read_over(channel, over).await.map(Some),
            NextTurn::Ask(ask) => bot.read_ask(channel, ask).await,
            NextTurn::News(watch) => {
                use rho_protocol::{MessageOrigin, RhoNotice};
                let news = rho_sessions::app::pull_request_news::updates(watch.news());
                Ok(Some(        rho_bot::AskedTurn {
            prompt: format!("[Rho] News of a pull request you watch for someone here. Post only if it is what they asked for: else end your turn without a post.\n\n{news}"),
            images: Vec::new(),
            origin: MessageOrigin::rho(RhoNotice::Notification),
            brings: None,
        }))
            }
        };
        let mut asked = match read {
            Ok(Some(asked)) => asked,
            Ok(None) => return Ok(true),
            Err(error) if error.is_lasting() => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::bot_turns", %channel, %error, "could not read what a turn is for");
                next.give_up(bot, channel);
                return Ok(true);
            }
            Err(error) => return Err(error.into()),
        };
        let brings = asked.brings.take();
        let (moved, changed) = (session.queue.moved(), bot.changed());
        let started = self.start_bot_turn(&session, asker, /*key*/ None, || {
            let answers = session.id.as_str();
            let taken = match &next {
                NextTurn::Ask(ask) => bot.take_ask(channel, ask, answers)?,
                NextTurn::Over(over) => bot.take_over_work(channel, over, answers)?,
                // It waits until it is told, should Rho end first.
                NextTurn::News(_) => true,
            };
            Ok(taken.then_some(asked))
        });
        let (turn, prompt) = match started {
            Ok(Some(started)) => started,
            not_started => {
                // Should it have been taken by then.
                bot.turn_was(channel, TurnWas::Unread);
                let busy = Some(ErrorCode::SessionBusy);
                if not_started.as_ref().err().and_then(RpcError::error_code) == busy {
                    // A turn, or a message sent before this, goes first. It
                    // may wait for an @ that is gone or was written anew.
                    session.run_what_waits();
                    // An older @ may be found meanwhile too.
                    tokio::select! {
                        () = moved => {}
                        () = changed => {}
                        () = tokio::time::sleep(MAX_PAUSE) => {}
                    }
                    return Ok(true);
                }
                return not_started.map(|_| true);
            }
        };
        // As soon as the session has them: the owner may write in the Rho chat
        // before the turn ends.
        let brought = async {
            if let (Some(message), Some(brings)) = (prompt.settled().await, brings) {
                bot.brought(channel, &session.id, message, &brings);
            }
        };
        let answered = async {
            match &next {
                // It may post nothing, and goes on whatever they may do by now.
                NextTurn::News(_) => turn.await,
                NextTurn::Ask(ask) | NextTurn::Over(OverWork { ask, .. }) => {
                    self.follow_answer(bot, channel, &session, ask, turn).await
                }
            }
        };
        let (ended, ()) = tokio::join!(answered, brought);
        let was = match ended {
            // The next daemon says so.
            Ok(TurnEnd::Interrupted) => return Ok(false),
            _ if prompt.get().is_none() => TurnWas::Unread,
            Ok(TurnEnd::Completed) => TurnWas::Finished,
            Ok(TurnEnd::Cancelled | TurnEnd::TimedOut { .. } | TurnEnd::Failed(_)) => {
                TurnWas::CutShort
            }
            Err(error) => {
                tracing::error!(target: "rho_coding_agent::app::daemon_host::sessions::bot_turns", %channel, %error, "a channel's turn panicked");
                TurnWas::CutShort
            }
        };
        if let NextTurn::News(watch) = &next {
            bot.news_was_told(channel, watch, was == TurnWas::Finished);
        }
        if bot.wants_work(channel) {
            let modes = self.modes_of_work(bot).await.inspect_err(|error| {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::bot_turns", %channel, %error, "could not tell in which mode work would run");
            });
            bot.turn_with_work_was(channel, was, modes.ok());
        } else {
            bot.turn_was(channel, was);
        }
        self.name_bot_session(bot, place, session_to_wire(session.id.clone()))
            .await;
        Ok(true)
    }

    /// Starts a turn of `session` that `asker` asked for, on what `take`
    /// gives, and tells once the session has that. `take` runs once nothing
    /// refuses a turn any more, and `None` from it starts none. The caller
    /// claims the work in `take`; `key` identifies its saved prompt.
    pub(super) fn start_bot_turn(
        &self,
        session: &Arc<LoadedSession>,
        asker: Asker,
        key: Option<IdempotencyKey>,
        take: impl FnOnce() -> Result<Option<AskedTurn>, RpcError>,
    ) -> Result<Option<(JoinHandle<TurnEnd>, PromptMessage)>, RpcError> {
        let (turn, message, prompt) = {
            let Some(mut turn) = session.enter() else {
                return Ok(None);
            };
            self.refuse_when_stopping()?;
            Hold::admits_turn(turn.hold)?;
            if let SessionJob::Busy(job) = self.jobs.session_job(&session.id) {
                return Err(super::writing(&job, &session.id));
            }
            if turn.active.is_some() {
                return Err(RpcError::new(
                    rho_protocol::ErrorCode::SessionBusy,
                    "This turn has not settled.",
                ));
            }
            // Read the existing session's grant under the turn lock: a prompt
            // racing this one may have narrowed it.
            let grant = self.jobs.grant_of(&session.job).ok_or_else(stopping)?;
            let with = OpenWith::of_open(session, grant);
            let next = session.queue.next();
            let goes_first = next.is_some_and(|next| session.bot_goes_before(&next));
            if self.queue_due(session) && !goes_first {
                return Err(busy());
            }
            let Some(asked) = take()? else {
                return Ok(None);
            };
            let by = Some(PromptedBy::Agent);
            let AskedTurn {
                prompt,
                images,
                origin,
                brings: _,
            } = asked;
            let mut content = vec![wire::ContentBlock::Text { text: prompt }];
            content.extend(images);
            let prompt = Prompt::parse(&content).expect("Rho made its text and images");
            let message = Arc::new(Message {
                turn: wire::TurnId::new(Uuid::new_v4().hyphenated().to_string()),
                earlier: Vec::new(),
                key: key
                    .as_ref()
                    .map_or_else(KeyDigest::random, |key| KeyDigest::of(&session.id, key)),
                content,
                author: wire::PromptAuthor::Person,
                owner: Owner::Bot,
                shell_of: None,
                triggered: false,
                written_by: Some(origin),
                grant: with.grant.clone(),
                timeout_ms: None,
                answers: false,
                unattended: false,
                kept: false,
                steers: false,
                about: None,
                owed: false,
                sent_ms: unix_ms(),
                brought: None,
                claim: None,
            });
            match self.start_turn(
                session,
                &mut turn,
                &with,
                Some(&message),
                /*limit*/ None,
                by,
            )? {
                Entered::Started(turn) => (turn, message, prompt),
                Entered::SentAgain(_) | Entered::Queued { .. } | Entered::BehindWakeWait => {
                    return Ok(None)
                }
            }
        };
        let began = turn.message.clone();
        let turn = TurnTask {
            session: Arc::clone(session),
            turn,
            stopping: self.stopping.clone(),
            pull_requests: self.pull_requests.at_turn_end(),
        }
        .spawn(prompt, message, asker);
        Ok(Some((turn, began)))
    }

    /// Shows that the bot writes until `turn`, which answers `ask`, ended,
    /// and stops it at once when its asker may not ask any more. Returns how
    /// it ended.
    async fn follow_answer(
        &self,
        bot: &Bots,
        channel: ChannelId,
        session: &LoadedSession,
        ask: &Ask,
        mut turn: JoinHandle<TurnEnd>,
    ) -> Result<TurnEnd, JoinError> {
        // On its own, so that a slow Discord delays no cancel.
        let mut typing = Box::pin(async {
            let mut due = tokio::time::interval(TYPING);
            loop {
                due.tick().await;
                bot.show_typing(channel, ask).await;
            }
        });
        loop {
            let changed = bot.changed();
            if !bot.may_still_ask(channel, ask) {
                session.cancel_turn();
                // Half a request would hold up all others.
                drop(typing);
                return turn.await;
            }
            tokio::select! {
                ended = &mut turn => return ended,
                () = &mut typing => {}
                () = changed => {}
            }
        }
    }
}

#[cfg(test)]
#[path = "bot_turns_tests.rs"]
mod tests;
