//! Starting a session's turns: a prompt's, run in a [`TurnTask`], which
//! the session's job records as `running`, or, for a session another job
//! started, as `queued` for a slot in the daemon-wide budget (#1714).
//!
//! Every turn starts under a new [`TurnId`], which its prompt answers with
//! and its events carry. A prompt that names an idempotency key is safe to
//! send again (#1777): while the session knows the key (see
//! [`prompt_keys`](super::prompt_keys)), and the turn it started began or
//! may yet, the prompt starts nothing and answers as the first one does.

use rho_protocol::{
    ContentBlock, ErrorCode, IdempotencyKey, IdleWake, MessageOrigin, ProjectTrustMismatch,
    PromptAuthor, PromptedBy, RpcError, SessionCapability, SessionId, SessionPromptAnswer,
    SessionPromptQuery, SessionPromptResponse, SessionPromptSentParams, SessionPromptSentResponse,
    SessionSetup, TurnId,
};
use rho_sdk::CancellationToken;
use tokio::sync::watch;

use super::{
    super::{
        jobs::{JobId, JobState, StartTurnError, TurnRecord},
        subagents::TurnBudget,
        wire::{session_to_wire, state_event},
    },
    ended_early,
    engine::Engine,
    grant, marks, mode_cap,
    peer_hops::Tally,
    prompt_keys::{row_key, KeyDigest, PromptMessage, SentBefore},
    reopen::parse_session,
    sent_by::speaker,
    stopping, FirstTurn, Hold, LoadedSession, OpenWith, PromptStart, Queued, SessionLimit,
    Sessions, TurnKind, TurnLimit, TurnSlot, TurnTask,
};
use crate::{
    app::{
        bot::Asker, mesh::addressed::Addressed, prompt_content::Prompt,
        session_runtime::CancelCause,
    },
    caller_context::SESSION_ID_ENV,
    session::tree::MessageKey,
    session_environment::TrustMismatch,
};

/// A turn a prompt started, which its [`TurnTask`] runs.
pub(super) struct StartedTurn {
    pub(super) id: TurnId,
    pub(super) cancel: CancellationToken,
    /// The turn's place in the queue on the session's runtime.
    pub(super) runtime: Queued<Option<Engine>>,
    /// The turn's place in the daemon-wide budget's queue, for a session
    /// another job started (#1714); `None` runs once it has the runtime.
    /// Boxed: it would make every [`Entered`] as large as a started one.
    pub(super) budget: Option<Box<TurnBudget>>,
    /// Told how the turn began, once it has (see [`PromptStart`]).
    pub(super) start: watch::Sender<PromptStart>,
    /// The user message the turn inserts, once it has.
    pub(super) message: PromptMessage,
    /// The key the turn saves its user message under, when its prompt named
    /// an idempotency key (see [`row_key`]).
    pub(super) user_key: Option<MessageKey>,
    /// When the daemon cancels the turn as timed out; `None` sets no limit.
    /// Given to [`Sessions::start_turn`], so the turn runs under the limit
    /// its record was told of: a restart continues only a turn without one
    /// (see [`TurnRecord::continues_after_restart`]).
    pub(super) limit: Option<TurnLimit>,
}

impl StartedTurn {
    pub(super) fn receipt(&self) -> SentBefore {
        SentBefore {
            id: self.id.clone(),
            start: self.start.subscribe(),
            message: self.message.clone(),
        }
    }
}

/// The error for a prompt whose client's project trust is not its
/// session's, naming the variables that differ and what the client can do.
fn trust_mismatch(mismatch: &TrustMismatch) -> RpcError {
    let TrustMismatch {
        session_only,
        other_only,
    } = mismatch;
    let mut differences = Vec::new();
    if !session_only.is_empty() {
        differences.push(format!(
            "the session trusts its project through {}, which this client's environment does not set",
            session_only.join(", ")
        ));
    }
    if !other_only.is_empty() {
        differences.push(format!(
            "this client's environment sets {}, which the session was opened without",
            other_only.join(", ")
        ));
    }
    let names = |variables: &[&str]| variables.iter().map(|&name| name.to_owned()).collect();
    let data = serde_json::to_value(ProjectTrustMismatch {
        session_only: names(session_only),
        client_only: names(other_only),
    })
    .expect("a project trust mismatch serializes");
    RpcError::new(
        ErrorCode::ProjectTrustMismatch,
        format!(
            "{}, so the prompt did not run: open a session of your own, or prompt with the session's RHO_TRUST_PROJECT_* variables",
            differences.join(", and ")
        ),
    )
    .with_data(data)
}

/// How a prompt entered its session.
pub(super) enum Entered {
    /// Its turn started.
    Started(StartedTurn),
    /// Its key is one an earlier prompt named, whose turn it starts no
    /// second time: it answers as that turn's prompt does.
    SentAgain(SentBefore),
    /// It cancelled the wake wait under way (see [`TurnKind::WakeWait`]),
    /// and starts once that wait ended.
    BehindWakeWait,
}

impl Sessions {
    /// Starts a turn of the prompt's content on a session and returns once
    /// the turn began. The turn runs in a daemon task from then on. A
    /// session busy with a T3 wake wait gives way (see
    /// [`TurnKind::WakeWait`]). A prompt sent again with its key starts
    /// nothing and returns once the turn it started the first time began.
    pub(in crate::app::daemon_host) async fn prompt(
        &self,
        query: impl Into<SessionPromptQuery>,
    ) -> Result<SessionPromptAnswer, RpcError> {
        self.prompt_within(query.into(), /*limit*/ None).await
    }

    /// [`Self::prompt`], refused before its turn starts when its session is
    /// beyond `limit`, a linked machine's.
    pub(in crate::app::daemon_host) async fn prompt_within(
        &self,
        query: SessionPromptQuery,
        limit: Option<&SessionLimit>,
    ) -> Result<SessionPromptAnswer, RpcError> {
        let answers = query.from_frontend();
        let from_person = query.from_person();
        let from = query.from;
        let unattended = query.unattended;
        // Only a linked machine says that its person approved the work.
        let for_bot = query.for_bot.filter(|_| limit.is_some());
        let params = query.params;
        self.refuse_when_stopping()?;
        let key = params.idempotency_key;
        if key.as_ref().is_some_and(|key| key.as_str().is_empty()) {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "the prompt's idempotency key is empty",
            ));
        }
        if params.author == PromptAuthor::Unknown {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "the prompt's author is one this daemon does not know",
            ));
        }
        let prompt = Prompt::parse(&params.content).map_err(|error| {
            RpcError::new(
                ErrorCode::InvalidParams,
                format!("could not read the prompt: {error}"),
            )
        })?;
        // A client's prompt carries no setup, so it reopens a session with
        // only what its file keeps.
        let mut with = OpenWith::under(
            grant::asked(params.grant, &params.environment)?,
            &params.environment,
            SessionSetup::default(),
        )?;
        // A grant that limits the turn is session control's, as a person's
        // client sends none.
        let sender = if with.grant.is_root() {
            marks::Sender::Person
        } else {
            marks::Sender::SessionControl
        };
        // Behind session control's there is no client to choose one, so the
        // session reopens able to do what it could.
        if sender == marks::Sender::SessionControl {
            let id = parse_session(&params.session)?;
            if let Some(cap) = with.grant.scope.max_mode {
                self.refuse_closed_above(&id, cap, limit)?;
            }
            with.setup = self.last_setup(&id);
        }
        // The session whose turn sends the prompt, whose hops it may count
        // (see `peer_hops`). Only session control names one: a person's
        // prompt is theirs, whatever it says.
        let prompter = match (sender, limit) {
            (marks::Sender::Person, _) => None,
            (marks::Sender::SessionControl, limit) => self.prompter(limit, from),
        };
        // An agent's connection, such as `rho mcp serve`'s, is no person's,
        // though it names no session.
        let prompted_by = match sender {
            marks::Sender::Person if from_person => PromptedBy::Person,
            marks::Sender::Person | marks::Sender::SessionControl => PromptedBy::Agent,
        };
        self.check_channel_sender(&params.session, prompted_by)?;
        if prompted_by == PromptedBy::Agent {
            self.limit_hooks_to(&parse_session(&params.session)?, &mut with);
            let prompting = prompter
                .as_ref()
                .and_then(|prompter| self.loaded_above(prompter));
            with = with.watched_like(prompting.as_deref());
        } else if unattended {
            with = with.watched_like(None);
        }
        let agent = prompter.as_ref().and_then(Addressed::local);
        // One that a session's shell sent, as with `rho run --detach`, names
        // that session only in its environment.
        let agent = agent
            .cloned()
            .map(session_to_wire)
            .or_else(|| with.environment.read(SESSION_ID_ENV).map(SessionId::new));
        let speaker = speaker(agent.as_ref(), prompted_by == PromptedBy::Person);
        let mut written_by = prompter
            .as_ref()
            .and_then(|prompter| self.written_by(prompter, limit));
        let is_for_bot = for_bot.is_some();
        if let Some(work) = for_bot {
            written_by = Some(MessageOrigin::approved_work(work.asker, work.task));
        }
        // The most permissive mode the prompter's grant lets a session it
        // prompts run in, as a linked machine's line carries.
        let cap = with.grant.scope.max_mode;
        // Refused before a turn starts, rather than failing it.
        let attaches = params
            .content
            .iter()
            .any(|block| matches!(block, ContentBlock::Image { .. }));
        let (job, sent, sent_again) = loop {
            let (session, entered) = self
                .enter_session(
                    &params.session,
                    &with,
                    FirstTurn::Prompt,
                    |session, turn| {
                        if let Some(limit) = limit {
                            limit.admits_turn(session, turn)?;
                            if is_for_bot && !self.jobs.started_from(&session.job, &limit.peer) {
                                return Err(limit.refused("it did not start this session"));
                            }
                        }
                        if let Some(cap) = cap {
                            mode_cap::refuse_above(session, turn, cap)?;
                        }
                        if attaches {
                            session.require(SessionCapability::Attachments)?;
                        }
                        // Checked and counted under the prompted session's
                        // turn lock, so its prompts count one at a time. A
                        // prompt sent again starts nothing, so counts nothing.
                        let sent_again = key
                            .as_ref()
                            .is_some_and(|key| turn.keys.sent_with(&session.id, key).is_some());
                        if is_for_bot && !sent_again && self.has_begun(&session.id) {
                            return Err(RpcError::new(
                                ErrorCode::InvalidParams,
                                format!("session {} was told something else first", session.id),
                            ));
                        }
                        // A turn the daemon starts may still queue behind
                        // a switch, which refuses to move past it.
                        if !sent_again {
                            session.check_chat_prompt(prompted_by, unattended)?;
                            Hold::admits_prompt(turn.hold)?;
                        }
                        let tally = if sent_again {
                            Tally::Untracked
                        } else {
                            self.tally(sender, prompter.as_ref(), session)?
                        };
                        let timeout = params.timeout_ms.map(TurnLimit::starting_now);
                        let entered = self.start_turn(
                            session,
                            turn,
                            &with,
                            key.clone(),
                            timeout,
                            Some(prompted_by),
                        )?;
                        if let Entered::Started(started) = &entered {
                            if prompted_by == PromptedBy::Person {
                                self.background_history.prompted(&session.id);
                            }
                            if let Some(by) = speaker {
                                self.triggers.spoke(by, &params.session);
                            }
                            if answers
                                && prompted_by == PromptedBy::Person
                                && params.author == PromptAuthor::Person
                            {
                                session.feed.person_prompt(&params.content);
                            }
                            // A linked machine's that names no session is its
                            // person's, who is this one's.
                            let by_owner = limit.is_some() && prompter.is_none() && !is_for_bot;
                            if by_owner || prompted_by == PromptedBy::Person {
                                self.person_wrote_in(session);
                            }
                            session.show_until_titled(&params.content);
                            tally.record(&self.jobs, session, &started.id);
                        }
                        Ok(entered)
                    },
                )
                .await?;
            match entered {
                Entered::Started(turn) => {
                    let sent = turn.receipt();
                    let job = session.job.clone();
                    // Spawned before anything awaits, so the turn runs and
                    // records its end apart from this request: the
                    // transport joins every request it read, but this one
                    // stops waiting once the daemon stops.
                    let direct = answers && !unattended && limit.is_none() && written_by.is_none();
                    let asker = if prompted_by == PromptedBy::Person
                        && (direct || session.channel().is_some())
                    {
                        Asker::Owner
                    } else {
                        Asker::Other
                    };
                    TurnTask {
                        session,
                        turn,
                        stopping: self.stopping.clone(),
                        pull_requests: self.pull_requests.at_turn_end(),
                    }
                    .spawn(
                        prompt,
                        params.author,
                        sender,
                        written_by.take(),
                        asker,
                    );
                    break (job, sent, /*sent_again*/ false);
                }
                Entered::SentAgain(sent) => {
                    // No turn of its own takes the results it held for one.
                    session.release_wake_for_prompt();
                    break (session.job.clone(), sent, /*sent_again*/ true);
                }
                // Free once the cancelled wait recorded its end.
                Entered::BehindWakeWait => drop(session.engine.lock().await),
            }
        };
        super::line::took_place(&params.session);
        self.answer_prompt(&job, sent, sent_again).await
    }

    /// How [`Self::prompt`] answers a prompt sent again with `params`' key,
    /// which an earlier prompt on the session named, starting nothing:
    /// `None` when the session knows no such prompt, as when that prompt's
    /// turn ended before it began, or when the daemon has not loaded the
    /// session, which a prompt then reopens to look the key up.
    pub(in crate::app::daemon_host) async fn prompt_sent(
        &self,
        params: SessionPromptSentParams,
    ) -> Result<SessionPromptSentResponse, RpcError> {
        self.refuse_when_stopping()?;
        let Some(session) = self.loaded_session(&params.session).await? else {
            return Ok(SessionPromptSentResponse::new(None));
        };
        let sent = session
            .turn()
            .keys
            .sent_with(&session.id, &params.idempotency_key);
        let Some(sent) = sent else {
            return Ok(SessionPromptSentResponse::new(None));
        };
        match self
            .answer_prompt(&session.job, sent, /*sent_again*/ true)
            .await
        {
            Ok(answer) => Ok(SessionPromptSentResponse::new(Some(answer))),
            Err(error) if error.error_code() == Some(ErrorCode::TurnEnded) => {
                Ok(SessionPromptSentResponse::new(None))
            }
            Err(error) => Err(error),
        }
    }

    /// Answers the prompt that started `sent`'s turn on session job `job`,
    /// or, when it was `sent_again`, one that named its key again, once the
    /// turn began and that is on disk.
    pub(super) async fn answer_prompt(
        &self,
        job: &JobId,
        sent: SentBefore,
        sent_again: bool,
    ) -> Result<SessionPromptAnswer, RpcError> {
        let SentBefore {
            id,
            mut start,
            message,
        } = sent;
        // Once the daemon stops, the turn goes on until the stop drains it.
        tokio::select! {
            biased;
            _ = start.wait_for(|start| *start != PromptStart::Pending) => {}
            () = self.stopping.cancelled() => {}
        }
        // Read again: the turn may have answered as the stop came, and
        // accepts nothing from here on (see `DaemonView::accept`).
        match &*start.borrow() {
            PromptStart::Began => {}
            PromptStart::Ended(outcome) => return Err(ended_early(outcome)),
            // Only a turn the daemon's stop interrupted, or one whose task
            // the exiting runtime dropped, never says.
            PromptStart::Pending => return Err(stopping()),
        }
        // A daemon killed right after the answer still knows the prompt.
        self.jobs.saved(job).await;
        let response = SessionPromptResponse { turn: id };
        if !sent_again {
            return Ok(SessionPromptAnswer::new(response, message.get()));
        }
        // A turn queued for capacity began before it inserted its message:
        // one sent again answers with that message, once it is in.
        tokio::select! {
            biased;
            message = message.settled() => Ok(SessionPromptAnswer::retry(response, message)),
            () = self.stopping.cancelled() => Err(stopping()),
        }
    }

    /// Starts a turn of a prompt sent with `with`, naming `key`, under
    /// `limit`, on `session`, whose turn lock `turn` is held, unless the
    /// session is busy or being deleted, or the prompt was sent before.
    /// `prompted_by` is who is behind the turn, `None` only for one that
    /// continues a turn whose record does not say.
    pub(super) fn start_turn(
        &self,
        session: &LoadedSession,
        turn: &mut TurnSlot,
        with: &OpenWith,
        key: Option<IdempotencyKey>,
        limit: Option<TurnLimit>,
        prompted_by: Option<PromptedBy>,
    ) -> Result<Entered, RpcError> {
        // The turn queues on the runtime behind the changes, so they apply
        // first, the prompt waiting for them; not behind a switch under way.
        Hold::admits_turn(turn.hold)?;
        // Before anything of the session changes: its job, its feed, and
        // the clients attached to it stay as they were.
        if session.bot.as_ref().is_some_and(|bot| !bot.is_current()) {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "This session is no longer the bot's. It can only be read.",
            ));
        }
        // The bot's trusts no project, whoever prompts it.
        let environment = &session.environment;
        let mismatch = environment.trust_mismatch(&with.environment, with.hooks);
        if let Some(mismatch) = mismatch.filter(|_| session.bot.is_none()) {
            return Err(trust_mismatch(&mismatch));
        }
        let digest = key.as_ref().map(|key| KeyDigest::of(&session.id, key));
        if let Some(sent) = digest
            .as_ref()
            .and_then(|digest| turn.keys.sent_before(digest))
        {
            return Ok(Entered::SentAgain(sent));
        }
        // A restart continues the turn, once it began, with one the daemon
        // starts, under no limit (see `restart_resume`): only for a client
        // that takes such turns, and only for a turn that had no limit to
        // lose. A session the daemon takes turns for though no client
        // asked, as one that reports to its starter, has no client to attach
        // and continue it, so its starter is told it was interrupted instead
        // (see `peer_wake`). So does one a prompt reopened with the setup of
        // a client that closed it, unless a client follows it by now. A
        // channel's asker is told so too (see `bot_turns`).
        let client_takes_turns = session.setup.idle_wake == IdleWake::Turn
            && session.channel().is_none()
            && (!session.reopened_by_prompt || session.feed.followed());
        let record = TurnRecord {
            continues_after_restart: session.idle_wake.is_some()
                && client_takes_turns
                && limit.is_none(),
            prompted_by,
            ..TurnRecord::starting(digest.clone())
        };
        let id = record.id.clone();
        // A turn the daemon starts to deliver finished work has yet to take
        // it, so clients hear how that work ended before they hear the turn
        // begin.
        session.report_background();
        // A turn that takes the place of the one that would continue a turn
        // the restart interrupted leaves that turn interrupted: a starter on
        // another machine is handed its end before this turn's record
        // replaces it (see `restart_resume`).
        if self.restart_resumes.waits(&session.id) {
            session.hand_over_remote();
        }
        // Told under the turn lock, which the last turn's end is told under
        // too, so the feed never says `running` before the last turn's end,
        // nor a turn's end after the next turn began; and with the job's
        // move, so a client that saw it in the job list attaches to it.
        let started = session.feed.publish_change(|| {
            let started = self
                .jobs
                .start_turn(&session.job, record, with.grant.clone());
            let told = started.as_ref().ok().map(|(moved, _)| state_event(moved));
            (started, told)
        });
        let (budget, grant) = match started {
            Ok((moved, grant)) => {
                // This turn takes the place of the one that would continue
                // a turn the restart interrupted (see `restart_resume`).
                self.restart_resumes.take(&session.id);
                let budget = (moved.state == JobState::Queued)
                    .then(|| Box::new(self.subagents.queue_turn(&session.job)));
                // A turn takes the session's results, so whatever gave up
                // waking it for them looks again once this turn ends.
                session.rearm_wake();
                // What the turn owes, and whom (see `peer_wake`), and that
                // it heard from nobody yet (see `peer_hops`).
                self.owe_for_turn(session, &id, key.as_ref());
                session.peer_wake.turn_began();
                (budget, grant)
            }
            Err(StartTurnError::Busy) => match turn.kind {
                TurnKind::Prompt => {
                    return Err(RpcError::new(
                        ErrorCode::SessionBusy,
                        "session already has a turn in progress",
                    ))
                }
                TurnKind::WakeWait => {
                    session.cancel_turn_for(turn, CancelCause::Stopped);
                    return Ok(Entered::BehindWakeWait);
                }
            },
            // An upgrade found the daemon idle a moment before.
            Err(StartTurnError::Closed) => return Err(stopping()),
            Err(StartTurnError::Unknown(_)) => {
                return Err(RpcError::new(
                    ErrorCode::InternalError,
                    format!("session's job {} is not recorded", session.job),
                ))
            }
        };
        // The turn's processes and hooks, and later turns' until another
        // prompt, start in the prompting client's environment, whose
        // project trust is the session's, carrying the grant the job gave
        // the turn: less than the prompt asked for when the job holds a
        // limit.
        // A channel's session keeps its own, which grants no trust.
        if session.channel().is_none() {
            session
                .environment
                .replace(grant::carrying(&grant, &with.environment));
        }
        turn.active = Some(id.clone());
        turn.end_settling();
        turn.cancel = CancellationToken::new();
        turn.kind = TurnKind::Prompt;
        turn.prompts += 1;
        let (start, started) = watch::channel(PromptStart::Pending);
        let message = PromptMessage::default();
        let user_key = digest.as_ref().map(|digest| row_key(digest, &id));
        if let Some(digest) = digest {
            let sent = SentBefore {
                id: id.clone(),
                start: started,
                message: message.clone(),
            };
            turn.keys.turn_started(digest, sent);
        }
        // Queued on the runtime under the turn lock the turn starts under,
        // as a change queues under it (see `configure`): a change counted
        // before this applies before the turn, and one sent once the job
        // said `running` waits for its end.
        Ok(Entered::Started(StartedTurn {
            id,
            cancel: turn.cancel.clone(),
            runtime: Queued::join(&session.engine),
            budget,
            start,
            message,
            user_key,
            limit,
        }))
    }
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;
