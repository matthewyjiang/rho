//! The turns that answer the @s of the machine's bot (see `crate::app::bot`).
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

use std::{collections::HashSet, sync::Arc, time::Duration};

use rho_protocol::{
    self as wire, ErrorCode, IdleWake, PermissionMode, PromptedBy, RpcError, SessionNewParams,
    SessionNewQuery, SessionRenameParams, SessionSetup,
};
use rho_sdk::{StopReason, UserInput};
use tokio::task::{JoinError, JoinHandle, JoinSet};

use super::{
    super::{
        jobs::{SessionJob, TurnEnd},
        wire::session_to_wire,
    },
    errors::stopping,
    hold::Hold,
    marks,
    new::Opener,
    open::{session_environment, OpenWith},
    prompt_keys::PromptMessage,
    reopen::{parse_session, FirstTurn},
    start::Entered,
    turn::DAEMON_COMMANDS,
    unattended::cannot_open,
    LoadedSession, Sessions, TurnTask,
};
use crate::{
    agent::BOT_AGENT_ID,
    app::{
        bot::{Ask, AskedTurn, Asker, Bots, ChannelId, Refused, TurnWas},
        prompt_content::Prompt,
        session_commands::{BuiltInCommand, CommandSet, Hosting},
        session_runtime::SessionRuntime,
    },
    caller_context::CallerContext,
    config::searches_x,
    workspace::{HooksSaid, ProjectTrust},
};

/// The first wait before a channel is tried again, doubled each time.
const MIN_PAUSE: Duration = Duration::from_secs(2);

/// The longest: what a person who mended it may be made to wait.
const MAX_PAUSE: Duration = Duration::from_secs(2 * 60);

/// How often Discord is told that the bot is writing, which it shows for
/// ten seconds.
const TYPING: Duration = Duration::from_secs(8);

/// A channel's folder is no project: its session trusts no hooks there.
const NO_HOOKS: HooksSaid = HooksSaid::Trust(ProjectTrust::Untrusted);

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
        match &self.channel {
            Some(_) => CHANNEL_COMMANDS,
            None => DAEMON_COMMANDS,
        }
    }

    /// Refuses a model of `provider` to a session that answers in a channel,
    /// if it [`searches_x`]: before one is switched to, which may hand it the
    /// conversation, and before each turn, as a config or an agent can name
    /// one too.
    pub(super) fn check_channel_model(&self, provider: &str) -> Result<(), String> {
        if self.channel.is_some() && searches_x(provider) {
            return Err("A session that answers in a Discord channel can't run on xAI, whose models search X by themselves.".to_owned());
        }
        Ok(())
    }

    /// Has a turn on `runtime` that `asker` asked for hold to the channel
    /// as it is now, if the session answers in one.
    pub(super) fn enter_channel(
        &self,
        runtime: &mut SessionRuntime,
        asker: Asker,
    ) -> anyhow::Result<()> {
        let Some(channel) = &self.channel else {
            return Ok(());
        };
        self.check_channel_model(&runtime.current_model().provider)
            .map_err(anyhow::Error::msg)?;
        channel.turn_began(asker);
        runtime.set_host_prompt(channel.host_prompt())
    }

    /// The turn's model stopped for `reason`, before another turn can begin.
    pub(super) fn channel_turn_stopped(&self, reason: StopReason) {
        if let (Some(channel), StopReason::EndTurn) = (&self.channel, reason) {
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
        let is_channels = self.bot.as_ref().is_some_and(named)
            || loaded().is_some_and(|session| session.channel.is_some());
        if sender == PromptedBy::Person || !is_channels {
            return Ok(());
        }
        Err(RpcError::new(
            ErrorCode::InvalidParams,
            "This session answers in a Discord channel. Only its owner can prompt it, in Rho.",
        ))
    }

    /// Refuses a channel's `folder` to all but the bot, and any other to the
    /// bot, as where a link leads: only in the folder itself is a session
    /// held to what its channel may.
    pub(super) fn check_bot_channel(
        &self,
        folder: &std::path::Path,
        opener: &Opener,
    ) -> Result<(), RpcError> {
        // By where it is, so that a daemon with the bot off refuses it too.
        let is_channel = crate::paths::bot_channel(folder, &self.rho_home).is_some();
        let refused = match (is_channel, opener == &Opener::Bot) {
            (true, true) | (false, false) => return Ok(()),
            (true, false) => "That folder is a Discord channel's. `rho bot` opens its one session.",
            (false, true) => "The channel's folder is a link to another.",
        };
        Err(RpcError::new(ErrorCode::InvalidParams, refused))
    }

    /// The session that answers in `channel`, for a person to read or
    /// prompt, started if there is none yet.
    pub(in crate::app::daemon_host) async fn open_bot_channel(
        &self,
        channel: ChannelId,
    ) -> Result<wire::SessionId, RpcError> {
        let session = self.channel_session(channel).await?;
        Ok(session_to_wire(session.id.clone()))
    }

    /// The session that answers in `channel`, loaded: the one that did, or a
    /// new one, if that is gone.
    async fn channel_session(&self, channel: ChannelId) -> Result<Arc<LoadedSession>, RpcError> {
        self.refuse_when_stopping()?;
        let bot = self.bot()?;
        // Before the lock: a login shell may be slow.
        let environment = self.login.environment().await;
        let setup = SessionSetup {
            idle_wake: IdleWake::Turn,
            ..SessionSetup::default()
        };
        let _opening = bot.opening().await;
        if let Some(session) = bot.session_of(channel)? {
            let with = OpenWith {
                environment: session_environment(&environment)?,
                setup: setup.clone(),
                hooks: NO_HOOKS,
                grant: CallerContext::ROOT,
            };
            let session = wire::SessionId::new(session);
            match self.session(&session, &with, FirstTurn::Daemon).await {
                // It was deleted, or had saved nothing as Rho stopped.
                Err(error) if error.error_code() == Some(ErrorCode::SessionNotFound) => {}
                opened => return opened,
            }
        }
        let folder = bot.folder(channel);
        std::fs::create_dir_all(&folder)
            .map_err(|error| Refused::NotSaved(format!("{}: {error}", folder.display())))?;
        let mut query = SessionNewQuery::from(SessionNewParams {
            cwd: folder,
            environment,
            agent: Some(BOT_AGENT_ID.to_owned()),
            setup,
            parent: None,
            grant: None,
            worktree: false,
        });
        // What it may do is less than any mode; this one says so.
        query.permission_mode = Some(PermissionMode::Plan);
        // Boxed, as `open_new` is: opening keeps much on the stack.
        let opened = Box::pin(self.open_new_for(query, Opener::Bot)).await?;
        let id = parse_session(&opened.session)?;
        let session = self.loaded().get(&id).cloned().ok_or_else(stopping)?;
        session.retitle(format!("#{}", bot.name_of(channel)?));
        bot.set_session(channel, id.as_str())?;
        Ok(session)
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
                    Err(error) => tracing::error!(%error, "a bot channel's task panicked"),
                },
            }
        }
    }

    /// Answers in `channel`, which it returns, until nothing waits there.
    async fn answer_channel(self: Arc<Self>, bot: Bots, channel: ChannelId) -> ChannelId {
        let mut pause = MIN_PAUSE;
        loop {
            match self.answer_next(&bot, channel).await {
                Ok(true) => pause = MIN_PAUSE,
                Ok(false) => return channel,
                Err(error) => {
                    tracing::warn!(%channel, %error, ?pause, "could not answer in a channel, which is tried again");
                    tokio::time::sleep(pause).await;
                    pause = (pause * 2).min(MAX_PAUSE);
                }
            }
        }
    }

    /// Says what is owed in `channel` and runs the turn of the next @, if
    /// one waits. Returns whether to look again.
    async fn answer_next(&self, bot: &Bots, channel: ChannelId) -> Result<bool, RpcError> {
        // First, as an @ over a limit gives Rho something to say.
        let next = bot.next_ask(channel)?;
        bot.say_owed(channel).await?;
        let Some(ask) = next else {
            return Ok(false);
        };
        let session = match self.channel_session(channel).await {
            Ok(session) => session,
            Err(error) if cannot_open(&error) => {
                tracing::warn!(%channel, %error, "could not open a channel's session");
                bot.cannot_answer(channel, &ask);
                return Ok(true);
            }
            Err(error) => return Err(error),
        };
        // Once a turn under way, or a compaction, let go of it.
        drop(session.engine.lock().await);
        let asked = match bot.read_ask(channel, &ask).await {
            Ok(Some(asked)) => asked,
            Ok(None) => return Ok(true),
            Err(error) if error.is_lasting() => {
                tracing::warn!(%channel, %error, "could not read an @");
                bot.cannot_answer(channel, &ask);
                return Ok(true);
            }
            Err(error) => return Err(error.into()),
        };
        let Some((turn, prompt)) = self.start_answer(bot, channel, &session, &ask, asked)? else {
            return Ok(true);
        };
        let ended = self.follow_answer(bot, channel, &session, &ask, turn).await;
        let was = match ended {
            // The next daemon says so.
            Ok(TurnEnd::Interrupted) => return Ok(false),
            _ if prompt.get().is_none() => TurnWas::Unread,
            Ok(TurnEnd::Completed) => TurnWas::Finished,
            Ok(TurnEnd::Cancelled | TurnEnd::TimedOut { .. } | TurnEnd::Failed(_)) => {
                TurnWas::CutShort
            }
            Err(error) => {
                tracing::error!(%channel, %error, "a channel's turn panicked");
                TurnWas::CutShort
            }
        };
        bot.turn_was(channel, was);
        self.name_after_channel(bot, channel, &session).await;
        Ok(true)
    }

    /// Starts the turn that answers `ask` in `session`, which is `channel`'s,
    /// on what `asked` read, and tells once it has that. `None` if the
    /// session or the @ changed meanwhile.
    fn start_answer(
        &self,
        bot: &Bots,
        channel: ChannelId,
        session: &Arc<LoadedSession>,
        ask: &Ask,
        asked: AskedTurn,
    ) -> Result<Option<(JoinHandle<TurnEnd>, PromptMessage)>, RpcError> {
        let grant = self.jobs.grant_of(&session.job).ok_or_else(stopping)?;
        let with = OpenWith {
            environment: session.environment.current(),
            setup: SessionSetup::default(),
            hooks: NO_HOOKS,
            grant,
        };
        let turn = {
            let Some(mut turn) = session.enter() else {
                return Ok(None);
            };
            // All that refuses a turn, before the @ is taken for it.
            self.refuse_when_stopping()?;
            Hold::admits_turn(turn.hold)?;
            if let SessionJob::Busy(job) = self.jobs.session_job(&session.id) {
                return Err(super::writing(&job, &session.id));
            }
            if !bot.take_ask(channel, ask, session.id.as_str())? {
                return Ok(None);
            }
            let by = Some(PromptedBy::Agent);
            let entered = self.start_turn(
                session, &mut turn, &with, /*key*/ None, /*limit*/ None, by,
            );
            match entered {
                Ok(Entered::Started(turn)) => turn,
                // With no key and no wake wait it starts, or is refused.
                Ok(Entered::SentAgain(_) | Entered::BehindWakeWait) => {
                    bot.turn_was(channel, TurnWas::Unread);
                    return Ok(None);
                }
                Err(error) => {
                    bot.turn_was(channel, TurnWas::Unread);
                    return Err(error);
                }
            }
        };
        let AskedTurn { prompt, origin } = asked;
        let message = turn.message.clone();
        let turn = TurnTask {
            session: Arc::clone(session),
            turn,
            stopping: self.stopping.clone(),
            pull_requests: self.pull_requests.service().clone(),
        }
        .spawn(
            Prompt {
                person: UserInput::text(prompt),
                context: Default::default(),
            },
            wire::PromptAuthor::Person,
            marks::Sender::SessionControl,
            Some(origin),
            Asker::At(ask.clone()),
        );
        Ok(Some((turn, message)))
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

    /// Saves `channel`'s name as `session`'s, unless it has it.
    async fn name_after_channel(&self, bot: &Bots, channel: ChannelId, session: &LoadedSession) {
        let Ok(name) = bot.name_of(channel) else {
            return;
        };
        let title = format!("#{name}");
        let params = SessionRenameParams {
            session: session_to_wire(session.id.clone()),
            title,
        };
        if let Err(error) = self.rename(params).await {
            tracing::debug!(%channel, %error, "could not name a channel's session");
        }
    }
}

#[cfg(test)]
#[path = "bot_turns_tests.rs"]
mod tests;
