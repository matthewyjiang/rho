//! The work a person approved for whoever asked the bot (see
//! `crate::app::bot`): an ordinary session of the person's, in a new worktree,
//! started by the private chat and in the mode the question named. The
//! channel's session can't reach it. The one thing that comes back is its
//! last answer, once the session is settled (see `settle`): what is over for
//! its clients is over for the channel.
//!
//! The record has each until its asker heard of the end, so a restart loses
//! none: a turn it interrupted goes on here, with no client needed.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use rho_protocol::{
    self as wire, AnswerStop, ErrorCode, IdleWake, RpcError, SessionNewParams, SessionNewQuery,
    SessionSetup, TurnId, TurnOutcome,
};
use rho_sdk::SessionId;
use tokio::task::JoinSet;

use super::{
    open::config_for_new,
    reopen::{parse_session, saved_file},
    restart_resume,
    triggers::untrusting,
    unattended::cannot_open,
    LoadedSession, Sessions, TurnTask,
};
use crate::{
    app::{
        bot::{Asker, Bots, Work},
        daemon_host::{jobs::SessionJob, wire::session_to_wire},
    },
    hooks::Presence,
    paths::BotPlace,
    permission::PermissionMode,
};

/// The wait before a session that is busy elsewhere is tried again.
const PAUSE: Duration = Duration::from_secs(30);

/// What a turn that ended with `outcome` answered. One that was stopped, by a
/// limit or a refusal too, has no answer, whatever it wrote before.
fn answered(outcome: TurnOutcome) -> Option<String> {
    let TurnOutcome::Answered {
        text,
        stop: AnswerStop::EndTurn,
    } = outcome
    else {
        return None;
    };
    Some(text).filter(|text| !text.trim().is_empty())
}

impl Sessions {
    /// The mode work would run in now: what a session gets that the private
    /// chat starts.
    pub(super) async fn mode_of_work(&self, bot: &Bots) -> Result<PermissionMode, RpcError> {
        let chat = self
            .bot_session(bot, BotPlace::Chat, Presence::NobodyThere)
            .await?;
        let chat = session_to_wire(chat.id.clone());
        match self.linked_child_mode(&chat).await? {
            Some(mode) => Ok(mode),
            None => Ok(config_for_new(&self.settings).await?.permission_mode),
        }
    }

    /// Opens the session that is to do `work`, which nothing prompts yet.
    pub(super) async fn open_work(
        &self,
        chat: &LoadedSession,
        work: &Work,
    ) -> Result<wire::SessionId, RpcError> {
        let mut query = SessionNewQuery::from(SessionNewParams {
            cwd: work.folder.clone(),
            environment: untrusting(self.login.environment().await).knowing_hooks_setting(),
            agent: None,
            setup: SessionSetup {
                idle_wake: IdleWake::Turn,
                ..SessionSetup::default()
            },
            parent: Some(session_to_wire(chat.id.clone())),
            grant: None,
            worktree: true,
        });
        // As the question said, whatever is set by now.
        query.permission_mode = Some(work.mode.into());
        let opened = self.open_new(query).await.map_err(|error| {
            tracing::warn!(%error, "could not open a session for the bot's work");
            RpcError::new(
                ErrorCode::SessionOpenFailed,
                "The session for this work could not be opened. The log says why.",
            )
        })?;
        Ok(opened.session)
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
        if bot.first_message(session).is_err() {
            return Ok(());
        }
        let answer = match self.work_ended(bot, session, earlier).await {
            Err(error)
                if error.error_code() == Some(ErrorCode::SessionNotFound)
                    || cannot_open(&error) =>
            {
                tracing::warn!(session, %error, "could not open the bot's work");
                None
            }
            answer => answer?,
        };
        // The next daemon goes on with one that this one's stop ended.
        if !self.stopping.is_cancelled() {
            bot.work_is_over(session, answer)?;
        }
        Ok(())
    }

    /// Whether session `id` has its first message, with which it is saved.
    async fn has_begun(&self, id: &SessionId) -> Result<bool, RpcError> {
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
        if self.loaded().contains_key(&id) || self.has_begun(&id).await? {
            return Ok(());
        }
        let Ok((work, _)) = bot.first_message(session) else {
            return Ok(());
        };
        let chat = self
            .bot_session(bot, BotPlace::Chat, Presence::NobodyThere)
            .await?;
        let another = match self.open_work(&chat, &work).await {
            Ok(another) => another,
            Err(error) if self.stopping.is_cancelled() => return Err(error),
            // Each try may leave a worktree behind, so there is one.
            Err(error) => {
                tracing::warn!(session, %error, "could not open the bot's work again");
                return Ok(bot.work_is_over(session, None)?);
            }
        };
        if let Err(error) = bot.work_moved(session, another.as_str()) {
            self.discard_session(&another).await;
            return Err(error.into());
        }
        Ok(())
    }

    /// Has the work of `session` begin or go on, and resolves once nothing of
    /// it runs any more, or the daemon stops. Returns its last answer.
    async fn work_ended(
        &self,
        bot: &Bots,
        session: &str,
        earlier: Option<&TurnId>,
    ) -> Result<Option<String>, RpcError> {
        let id = parse_session(&wire::SessionId::new(session))?;
        // By its turns: a session on another runtime has its file at once.
        let has_begun = match self.jobs.session_job(&id) {
            SessionJob::Last(job) => job.turn.is_some_and(|turn| turn.began),
            SessionJob::Busy(_) => true,
            SessionJob::New => false,
        };
        let loaded = self.session_unattended(&id).await?;
        let continued = {
            let mut turn = loaded.turn();
            self.resume_interrupted(&loaded, &mut turn)
        };
        if let Some(turn) = continued {
            TurnTask {
                session: Arc::clone(&loaded),
                turn,
                stopping: self.stopping.clone(),
                pull_requests: self.pull_requests.service().clone(),
            }
            .spawn_daemon(restart_resume::resume_turn());
        }
        if !has_begun {
            self.start_bot_turn(&loaded, Asker::Other, || {
                Ok(Some(bot.first_message(session)?.1))
            })?;
        }
        let settled = loaded.feed.until_settled().await;
        // A client can have it settle though something of it still runs.
        let is_left = || {
            let work = loaded.background.awaited();
            work.is_some_and(|work| work.outstanding())
        };
        match settled && !is_left() {
            true => Ok(self.answer_of_work(&id, earlier)),
            false => Ok(None),
        }
    }

    /// What the last turn of `session` answered. The `earlier` daemon's last
    /// doesn't count: more of the work may have run as that ended.
    fn answer_of_work(&self, id: &SessionId, earlier: Option<&TurnId>) -> Option<String> {
        let SessionJob::Last(job) = self.jobs.session_job(id) else {
            return None;
        };
        if job.turn.as_ref().map(|turn| &turn.id) == earlier {
            return None;
        }
        answered(job.outcome?)
    }

    fn last_turn(&self, session: &str) -> Option<TurnId> {
        let id = parse_session(&wire::SessionId::new(session)).ok()?;
        match self.jobs.session_job(&id) {
            SessionJob::Last(job) => job.turn.map(|turn| turn.id),
            SessionJob::New | SessionJob::Busy(_) => None,
        }
    }

    /// A person wrote in session `id`: how it ends is theirs to tell, if it is
    /// work of the bot.
    pub(super) fn person_wrote_in(&self, id: &SessionId) {
        if let Some(bot) = &self.bot {
            bot.person_wrote_in(id.as_str());
        }
    }
}

#[cfg(test)]
#[path = "bot_work_tests.rs"]
mod tests;
