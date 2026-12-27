//! The work a person approved for whoever asked the bot (see
//! `crate::app::bot`): an ordinary session of the person's, in a new worktree,
//! started by the private chat and in the mode the question named. The
//! channel's session can see how it goes and have it stopped, but neither read
//! it nor prompt it. What comes back is its last answer, or of what kind its
//! end was without one, once the session is settled (see `settle`): what is
//! over for its clients is over for the channel.
//!
//! The record has each until its asker heard of the end, so a restart loses
//! none: a turn it interrupted goes on here, with no client needed.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, MutexGuard, PoisonError},
    time::Duration,
};

use rho_protocol::{
    self as wire, AnswerStop, ErrorCode, IdempotencyKey, IdleWake, RpcError, SessionNewParams,
    SessionNewQuery, SessionSetup, TurnErrorKind, TurnId, TurnOutcome,
};
use rho_sdk::SessionId;
use tokio::task::JoinSet;

use super::{
    bot_hooks::wrong_hook,
    bot_work_there::at_most,
    new::Opener,
    open::config_for_new,
    reopen::{parse_session, saved_file},
    runtime_modes::opens_in_auto,
    triggers::untrusting,
    unattended::{cannot_open, OpenedFor},
    worktree_repos::{needs_programs, NotOpened as NoSession, ReadOn},
    LoadedSession, Sessions,
};
use crate::{
    app::{
        bot::{Asker, BotRegistry, Bots, Had, Modes, Refused, Told, Work, WorkStop},
        daemon_host::{
            jobs::{JobState, SessionJob, TurnEnd},
            wire::session_to_wire,
        },
        daemon_http::device_pair::machine_name,
    },
    hooks::{discover_for_cwd, HookConfigError, Presence},
    paths::BotPlace,
    permission::Away,
    workspace::{ProjectTrust, ProjectTrusts},
};

/// The wait before a session that is busy elsewhere is tried again.
const PAUSE: Duration = Duration::from_secs(30);

/// What may cost work in `folder`, whose own hooks have `trust`, a blocking
/// hook, for which it doesn't start with nobody there.
fn hook_missing_in(folder: &Path, trust: ProjectTrust) -> Option<HookConfigError> {
    let trusts = ProjectTrusts {
        hooks: trust,
        ..ProjectTrusts::UNTRUSTED
    };
    let hooks = discover_for_cwd(folder, trusts, &mut |_| {});
    hooks.may_miss_a_block().cloned()
}

/// Why approved work got no session. Each error is for its person to read.
#[derive(Debug)]
pub(super) enum NotOpened {
    /// It may get one later, as when the other machine is back.
    Later(RpcError),
    Failed(RpcError),
    /// Another folder took the place of the one the question named.
    FolderElse,
}

/// How work ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum WorkEnd {
    Unknown,
    Answered(String),
    /// It failed or was stopped, and its session shows more of why.
    Stopped(WorkStop),
    /// It never began, for this reason, which is for its person alone.
    NotStarted(String),
}

impl From<TurnOutcome> for WorkEnd {
    /// How work ended whose last turn ended with `outcome`. One that was
    /// stopped, by a limit or a refusal too, has no answer, whatever it wrote
    /// before: that wasn't meant for the channel. Nor is an error's message.
    fn from(outcome: TurnOutcome) -> Self {
        Self::Stopped(match outcome {
            TurnOutcome::Answered { text, stop } => match stop {
                AnswerStop::EndTurn if text.trim().is_empty() => WorkStop::NoAnswer,
                AnswerStop::EndTurn => return Self::Answered(text),
                AnswerStop::MaxTokens => WorkStop::OutputLimit,
                AnswerStop::Refusal => WorkStop::Refused,
                // As a wake that found nothing left to tell.
                AnswerStop::Command => WorkStop::NoAnswer,
                AnswerStop::Unknown | _ => WorkStop::Unknown,
            },
            TurnOutcome::MaxSteps { .. } => WorkStop::StepLimit,
            TurnOutcome::Cancelled => WorkStop::Cancelled,
            TurnOutcome::TimedOut { .. } => WorkStop::TimedOut,
            TurnOutcome::Failed { error } => match error.kind {
                TurnErrorKind::Authentication => WorkStop::SignIn,
                TurnErrorKind::Provider => WorkStop::Provider,
                TurnErrorKind::Configuration => WorkStop::Configuration,
                TurnErrorKind::ToolHost
                | TurnErrorKind::ConversationNotRestored
                | TurnErrorKind::Other
                | TurnErrorKind::Unknown
                | _ => WorkStop::Failed,
            },
            TurnOutcome::Unknown | _ => WorkStop::Unknown,
        })
    }
}

impl WorkEnd {
    /// It was approved and may not start any more: `why`.
    pub(super) fn no_longer(why: &Refused) -> Self {
        tracing::warn!(%why, "approved work of the bot may not start any more");
        Self::NotStarted(match why {
            Refused::FolderAway(_) => {
                "This folder can't be opened now. The log says why.".to_owned()
            }
            why => format!("This can't start any more: {why}."),
        })
    }
}

impl NotOpened {
    pub(super) fn failed(why: impl Into<String>) -> Self {
        Self::Failed(RpcError::new(ErrorCode::SessionOpenFailed, why))
    }
}

impl Sessions {
    /// What decides the mode work would run in now: that of a session the
    /// private chat starts.
    pub(super) async fn modes_of_work(&self, bot: &Bots) -> Result<Modes, RpcError> {
        let chat = self
            .bot_session(bot, BotPlace::Chat, Presence::PersonThere)
            .await?;
        let (chosen, runtime) = self
            .chosen_for_children(&session_to_wire(chat.id.clone()))
            .await?;
        let config = config_for_new(&self.settings).await?;
        // No other runtime asks Rho's classifier before each tool.
        let runs_auto = matches!(runtime, None | Some(wire::AgentRuntime::Rho))
            && opens_in_auto(&config, &self.login.environment().await).await?;
        Ok(Modes {
            chosen,
            otherwise: config.permission_mode,
            runs_auto,
        })
    }

    /// Opens the session that is to do `work`, which nothing prompts yet.
    pub(super) async fn open_work(
        &self,
        chat: &LoadedSession,
        work: &Work,
    ) -> Result<wire::SessionId, NotOpened> {
        if !work.may_run() {
            return Err(NotOpened::failed(
                "Work doesn't start in this mode any more. Ask again.",
            ));
        }
        if let Some(there) = &work.there {
            return self.open_work_there(chat, work, there).await;
        }
        // The setting's word, as `Opener::ApprovedWork` opens it by.
        let config = config_for_new(&self.settings).await;
        let config = config.map_err(NotOpened::Failed)?;
        let hooks = ProjectTrust::of_hooks_setting(&config);
        // Before a worktree is added for nothing.
        if let Some(problem) = hook_missing_in(&work.folder, hooks) {
            tracing::warn!(%problem, "a hook keeps the bot's work from starting");
            let why = format!("This can't start while {}.", wrong_hook(&problem));
            return Err(NotOpened::failed(why));
        }
        let mut query = SessionNewQuery::from(SessionNewParams {
            cwd: work.folder.clone(),
            environment: untrusting(self.login.environment().await).knowing_hooks_setting(),
            agent: None,
            setup: SessionSetup {
                idle_wake: IdleWake::Turn,
                ..SessionSetup::default()
            },
            parent: Some(session_to_wire(chat.id.clone())),
            // Nobody approves what its mode lets it do, so it starts, prompts and
            // steers no session in a looser mode, as one on a linked machine.
            grant: Some(at_most(work.mode).into()),
            worktree: true,
        });
        // As the question said, whatever is set by now.
        query.permission_mode = Some(work.mode.into());
        // Boxed, as `open_new` is: opening keeps much on the stack.
        let opened = Box::pin(self.try_open_new(query, Opener::ApprovedWork)).await;
        match opened {
            Ok(opened) if opened.options.permission_mode.current == work.mode.into() => {
                Ok(opened.session)
            }
            Ok(opened) => {
                self.discard_work(work, &opened.session).await;
                Err(NotOpened::failed(format!(
                    "The session for this work did not open in {}.",
                    work.mode.label()
                )))
            }
            Err(NoSession::NeedsPrograms(needs)) => {
                tracing::warn!(error = %needs, "could not open a session for the bot's work");
                let why = needs_programs(&needs, &ReadOn::Here);
                Err(NotOpened::failed(why))
            }
            Err(NoSession::Refused(error)) => {
                tracing::warn!(%error, "could not open a session for the bot's work");
                let why = "The session for this work could not be opened. The log says why.";
                Err(NotOpened::failed(why))
            }
        }
    }

    /// Follows the work that was approved, until the daemon starts stopping.
    pub(super) async fn follow_works(self: &Arc<Self>, bot: &Bots) {
        let mut tasks = JoinSet::new();
        let mut followed = HashSet::new();
        // Before any client can have one go on.
        let works = bot.works().into_iter();
        let mut earlier: HashMap<_, _> = works
            .filter_map(|session| Some((session.clone(), self.last_turn(&session)?)))
            .collect();
        loop {
            let changed = bot.changed();
            tokio::pin!(changed);
            // Before the look, so no change after it is missed.
            for session in bot.works() {
                if followed.insert(session.clone()) {
                    let earlier = earlier.remove(&session);
                    tasks.spawn(Arc::clone(self).follow_work(bot.clone(), session, earlier));
                }
            }
            tokio::select! {
                () = self.stopping.cancelled() => return,
                () = changed => {}
                Some(done) = tasks.join_next() => match done {
                    Ok(session) => drop(followed.remove(&session)),
                    // It is not followed again before Rho restarts.
                    Err(error) => tracing::error!(%error, "a task of the bot's work panicked"),
                },
            }
        }
    }

    /// Follows the work of `session`, which it returns, until it is over.
    /// `earlier` is the last turn an earlier daemon ran of it.
    async fn follow_work(
        self: Arc<Self>,
        bot: Bots,
        session: String,
        earlier: Option<TurnId>,
    ) -> String {
        while let Err(error) = self.open_lost_work(&bot, &session).await {
            tracing::warn!(session, %error, "could not open the bot's work again");
            tokio::time::sleep(PAUSE).await;
        }
        while let Err(error) = self
            .follow_to_the_end(&bot, &session, earlier.as_ref())
            .await
        {
            tracing::warn!(session, %error, "could not follow the bot's work");
            tokio::time::sleep(PAUSE).await;
        }
        session
    }

    async fn follow_to_the_end(
        &self,
        bot: &Bots,
        session: &str,
        earlier: Option<&TurnId>,
    ) -> Result<(), RpcError> {
        // Another session does it, or the person.
        let Ok(on) = bot.work_of(session) else {
            return Ok(());
        };
        let ended = match &on.work.there {
            Some(there) => Ok(self.work_ended_there(bot, &there.machine, session).await),
            None => self.work_ended(bot, session, earlier).await,
        };
        let end = match ended {
            Err(error)
                if error.error_code() == Some(ErrorCode::SessionNotFound)
                    || cannot_open(&error) =>
            {
                tracing::warn!(session, %error, "could not open the bot's work");
                if bot.work_ends(session) {
                    let id = parse_session(&wire::SessionId::new(session))?;
                    self.end_wakes(&id);
                    self.hold_queue_of(&id, /*problem*/ None);
                    match self.has_begun(&id) {
                        true => WorkEnd::Stopped(WorkStop::Cancelled),
                        // Stopped as it was about to begin.
                        false => WorkEnd::no_longer(&Refused::HadStopped),
                    }
                } else {
                    WorkEnd::Stopped(WorkStop::Unknown)
                }
            }
            end => end?,
        };
        // The next daemon goes on with one that this one's stop ended.
        if self.stopping.is_cancelled() {
            bot.work_goes_on(session);
            return Ok(());
        }
        let recorded = self.end_work(bot, session, end).await;
        recorded.inspect_err(|_| bot.work_goes_on(session))?;
        Ok(())
    }

    /// The work of `session` is over. Its person sees in the private chat if
    /// that was without an answer.
    pub(super) async fn end_work(
        &self,
        bot: &Bots,
        session: &str,
        end: WorkEnd,
    ) -> Result<(), Refused> {
        let (had, why, stop) = match end {
            WorkEnd::Unknown => return bot.delivery_unknown(session),
            WorkEnd::Answered(answer) => return bot.work_is_over(session, Ok(answer)),
            WorkEnd::Stopped(stop) => (Had::Begun, None, stop),
            WorkEnd::NotStarted(why) => (Had::NotBegun, Some(why), WorkStop::NotStarted),
        };
        // Read before it is over.
        let stopped = bot.stopped_work(session, had, &machine_name());
        bot.work_is_over(session, Err(stop))?;
        let Some((line, work)) = stopped else {
            return Ok(());
        };
        let chat = self.bot_session(bot, BotPlace::Chat, Presence::PersonThere);
        match chat.await {
            Ok(chat) => chat.leave_line_over(line, why, Some(work)),
            Err(error) => tracing::warn!(%error, "could not open the private chat"),
        }
        Ok(())
    }

    /// Deletes `opened`, a session just opened for `work` that isn't to run
    /// there, and its worktree. One on a linked machine was told nothing, so
    /// nothing of it is saved there; its id is that machine's word, and must
    /// not name a session here.
    pub(super) async fn discard_work(&self, work: &Work, opened: &wire::SessionId) {
        if work.there.is_some() {
            return;
        }
        let id = parse_session(opened);
        let Ok(SessionJob::Last(job)) = id.map(|id| self.jobs.session_job(&id)) else {
            return;
        };
        let made = job.made_worktree();
        let why = RpcError::new(ErrorCode::SessionOpenFailed, "its work isn't to run there");
        let undone = self.undo_opened(why, opened, &job.id, made.as_ref()).await;
        tracing::warn!(session = %opened, %undone, "undid a session opened for the bot's work");
    }

    /// Whether session `id` has a file: from its first message on, or from its
    /// start on another runtime.
    pub(super) async fn is_saved(&self, id: &SessionId) -> Result<bool, RpcError> {
        match saved_file(&self.rho_home, id).await {
            Ok(_) => Ok(true),
            Err(error) if error.error_code() == Some(ErrorCode::SessionNotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Rho ended before it could tell `session` its work, and so before that
    /// was saved: another session does it.
    async fn open_lost_work(&self, bot: &Bots, session: &str) -> Result<(), RpcError> {
        let id = parse_session(&wire::SessionId::new(session))?;
        // A linked machine says so itself, once asked to begin.
        let is_here = bot.work_of(session).is_ok_and(|on| on.work.there.is_none());
        if !is_here || self.loaded().contains_key(&id) || self.is_saved(&id).await? {
            return Ok(());
        }
        if bot.work_of(session)?.told == Told::Sending {
            return Ok(bot.delivery_unknown(session)?);
        }
        if bot.work_of(session)?.told != Told::Not {
            // It may have run there, and been deleted since.
            let end = WorkEnd::Stopped(WorkStop::Unknown);
            return Ok(self.end_work(bot, session, end).await?);
        }
        self.open_work_again(bot, session).await
    }

    /// Another session does the work of `session`, which was told nothing.
    pub(super) async fn open_work_again(&self, bot: &Bots, session: &str) -> Result<(), RpcError> {
        let work = bot.work_of(session)?.work;
        if let Err(why) = bot.may_still_start(session).await {
            let end = WorkEnd::no_longer(&why);
            return Ok(self.end_work(bot, session, end).await?);
        }
        let chat = self
            .bot_session(bot, BotPlace::Chat, Presence::PersonThere)
            .await?;
        let another = match self.open_work(&chat, &work).await {
            Ok(another) => another,
            Err(NotOpened::Later(error)) => return Err(error),
            Err(NotOpened::Failed(error)) if self.stopping.is_cancelled() => return Err(error),
            // Its person sees that it stopped, rather than Rho trying for ever.
            Err(error) => {
                tracing::warn!(session, ?error, "could not open the bot's work again");
                let why = match error {
                    NotOpened::Later(error) | NotOpened::Failed(error) => error.message,
                    NotOpened::FolderElse => {
                        "Another folder took the place of the approved one.".to_owned()
                    }
                };
                let end = WorkEnd::NotStarted(why);
                return Ok(self.end_work(bot, session, end).await?);
            }
        };
        let moved = self.bots.start_work(another.as_str(), || {
            bot.work_moved(session, another.as_str())
        });
        if let Err(error) = moved {
            self.discard_work(&work, &another).await;
            return Err(error.into());
        }
        Ok(())
    }

    /// Has the work of `session` begin or go on, and resolves once nothing of
    /// it runs any more, or the daemon stops. Returns how it ended.
    async fn work_ended(
        &self,
        bot: &Bots,
        session: &str,
        earlier: Option<&TurnId>,
    ) -> Result<WorkEnd, RpcError> {
        let id = parse_session(&wire::SessionId::new(session))?;
        let has_begun = self.has_begun(&id);
        if !has_begun {
            if bot.work_of(session)?.told == Told::Sending {
                return Ok(WorkEnd::Unknown);
            }
            if let Err(why) = bot.may_still_start(session).await {
                return Ok(WorkEnd::no_longer(&why));
            }
        }
        let loaded = self.session_unattended(&id, OpenedFor::DaemonTurn).await?;
        if bot.work_of(session)?.told != Told::Yes {
            *loaded.works_for() = Some(bot.clone());
        }
        self.go_on_interrupted(&loaded);
        if !has_begun {
            // Once, also if this Rho ends before it hears that it began.
            let key = Some(IdempotencyKey::new(session));
            self.start_bot_turn(&loaded, Asker::Other, key, || {
                if self.loaded_mode(&loaded.id) != Some(bot.work_of(session)?.work.mode) {
                    return Err(Refused::MayNotStart.into());
                }
                let first = bot.first_message(session)?;
                bot.telling_work(session)?;
                Ok(Some(first.into()))
            })?;
        }
        let settled = tokio::select! {
            biased;
            settled = loaded.feed.until_settled() => settled,
            () = bot.stop_wanted(session) => {
                // Neither what it waits on nor a message that waits may start
                // another turn.
                loaded.stop_and_hold_wake();
                loaded.feed.until_settled().await
            }
        };
        // A client can have it settle though something of it still runs.
        let is_left = || {
            let work = loaded.background.awaited();
            work.is_some_and(|work| work.outstanding())
        };
        // Taken away while its first turn waited to begin. One that began has
        // `told` behind if that couldn't be saved.
        let is_untold = bot.work_of(session).is_ok_and(|on| on.told != Told::Yes);
        if is_untold && !self.has_begun(&id) {
            if let Err(why) = bot.still_allowed(session) {
                return Ok(WorkEnd::no_longer(&why));
            }
        }
        let stopped = bot.work_ends(session);
        let end = match self.end_of_work(&id, earlier) {
            // More of it was still to come.
            WorkEnd::Answered(_) | WorkEnd::Stopped(WorkStop::NoAnswer)
                if !settled || is_left() =>
            {
                WorkEnd::Stopped(WorkStop::Unknown)
            }
            end => end,
        };
        if !stopped {
            return Ok(end);
        }
        self.end_wakes(&id);
        loaded.background.end_children().await;
        Ok(match end {
            // Also if a restart, or an error of its own, came first.
            WorkEnd::Stopped(_) => WorkEnd::Stopped(WorkStop::Cancelled),
            end => end,
        })
    }

    /// Ends what the stopped work of session `id` had set to wake it later,
    /// when nobody follows it: its own triggers and its pull request watches.
    fn end_wakes(&self, id: &SessionId) {
        self.triggers.end_added_by(&session_to_wire(id.clone()));
        self.pull_requests.service().end_watches(id);
    }

    /// Whether session `id` had a turn. By its turns, as one on another
    /// runtime has its file at once.
    pub(super) fn has_begun(&self, id: &SessionId) -> bool {
        match self.jobs.session_job(id) {
            SessionJob::Last(job) => job.turn.is_some_and(|turn| turn.began),
            SessionJob::Busy(_) => true,
            SessionJob::New => false,
        }
    }

    /// How the last turn of session `id` ended. The `earlier` daemon's last
    /// doesn't count: more of the work may have run as that daemon ended.
    fn end_of_work(&self, id: &SessionId, earlier: Option<&TurnId>) -> WorkEnd {
        let SessionJob::Last(job) = self.jobs.session_job(id) else {
            return WorkEnd::Stopped(WorkStop::Unknown);
        };
        let is_earlier = job.turn.as_ref().map(|turn| &turn.id) == earlier;
        if is_earlier || job.state == JobState::Ended(TurnEnd::Interrupted) {
            return WorkEnd::Stopped(WorkStop::Interrupted);
        }
        job.outcome
            .map_or(WorkEnd::Stopped(WorkStop::Unknown), WorkEnd::from)
    }

    fn last_turn(&self, session: &str) -> Option<TurnId> {
        let id = parse_session(&wire::SessionId::new(session)).ok()?;
        match self.jobs.session_job(&id) {
            SessionJob::Last(job) => job.turn.map(|turn| turn.id),
            SessionJob::New | SessionJob::Busy(_) => None,
        }
    }

    /// Whether `session` has work of the bot whose turn is yet to begin, as
    /// while it waits for a slot. Until then only the bot's record holds the
    /// work, so no message is kept that would run in its place after a
    /// restart, or that would end the record.
    pub(super) fn work_waits_to_begin(&self, session: &LoadedSession) -> bool {
        let has_work = self
            .bots
            .all()
            .iter()
            .any(|bot| bot.has_work_of(session.id.as_str()));
        let turn = || self.jobs.get(&session.job)?.turn;
        has_work && !turn().is_some_and(|turn| turn.began)
    }

    /// A person wrote in `session`: how it ends is theirs to tell, if it is
    /// work of the bot.
    pub(super) fn person_wrote_in(&self, session: &LoadedSession) {
        *session.works_for() = None;
        for bot in self.bots.all() {
            if bot.has_work_of(session.id.as_str()) {
                bot.person_wrote_in(session.id.as_str());
            }
        }
    }
}

/// The person of session `id` is away while it does the bot's work, until
/// [`Sessions::person_wrote_in`] or its channel heard how it ended.
pub(super) fn away_from_work(bots: &BotRegistry, id: &SessionId) -> Away {
    let (bots, id) = (bots.clone(), id.clone());
    Away::when(move || bots.all().iter().any(|bot| bot.has_work_of(id.as_str())))
}

impl LoadedSession {
    /// Declines what the session asks while its person is
    /// [away](away_from_work). Only in Auto: in another mode the work waits
    /// for them.
    pub(super) fn decline_questions_while_away(self: &Arc<Self>, bots: &BotRegistry) {
        let (away, asking) = (away_from_work(bots, &self.id), Arc::downgrade(self));
        let in_auto = move || {
            let mode = |session: Arc<Self>| session.feed.options().permission_mode.current;
            asking.upgrade().map(mode) == Some(wire::PermissionMode::Auto)
        };
        let mut inputs = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
        inputs.away = Away::when(move || away.is_now() && in_auto());
    }

    fn works_for(&self) -> MutexGuard<'_, Option<Bots>> {
        self.works_for
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a turn may begin, as far as approved work goes: its first may
    /// have waited for long. Later ones aren't asked about.
    pub(super) fn may_begin_work(&self) -> bool {
        let mut works_for = self.works_for();
        let may_begin = works_for
            .as_ref()
            .is_none_or(|bot| bot.may_begin(self.id.as_str()));
        if may_begin {
            *works_for = None;
        }
        may_begin
    }
}

#[cfg(test)]
#[path = "bot_work_tests.rs"]
mod tests;
