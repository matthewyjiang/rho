//! The work of the bot on a linked machine (see `bot_work`): its session is
//! that machine's, started over the link as the private chat's own would be.
//! This one looks at it from time to time until nothing of it runs, so it
//! holds nobody else's reading up, and a machine that is off for a while, or
//! a restart of this one, loses nothing.
//!
//! Work that a restart of that machine's Rho cut off reads as stopped, but
//! not at once: that Rho wakes a session it lost a background process of.

use std::time::Duration;

use rho_protocol::{
    self as wire,
    methods::{SessionCancel, SessionNewQueried, SessionPromptQueried},
    BotWorkFor, ClientEnvironment, ClientError, DaemonIdentity, ErrorCode, IdempotencyKey,
    IdleWake, JobState, PromptAuthor, RpcError, SessionAddress, SessionCancelParams,
    SessionNewParams, SessionNewQuery, SessionPromptParams, SessionPromptQuery, SessionSetup,
    StreamId,
};

use super::{
    bot_work::{NotOpened, WorkEnd},
    reopen::parse_session,
    unattended::cannot_open,
    unload::UNLOAD_IDLE_AFTER,
    LoadedSession, Sessions,
};
use tokio::time::Instant;
use uuid::Uuid;

use crate::{
    app::{
        bot::{
            link_for_work, link_to, refused, said_there, Bots, NoAnswer, NoStart, Refused, There,
            Told, Work, WorkStop, FOLDER_ELSE,
        },
        daemon_host::{jobs::SessionJob, wire::session_to_wire},
        daemon_http::device_pair::machine_name,
        mesh::{
            children::{ChildStarter, Heard, RemoteChild},
            reach::MeshReach,
            supervisor::PeerLink,
        },
        pull_requests::unix_ms,
        session_control::{look, Look, WaitResult},
    },
    caller_context::{CallerContext, ModeCap, Scope},
    permission::PermissionMode,
};

/// The wait between two looks: one small call each, and an end is news to
/// people who waited for minutes.
const LOOK_EVERY: Duration = Duration::from_secs(10);

/// How long an end that may not be the last word has to stay so. A Rho that
/// restarted gives clients half this long to come back, then wakes the
/// sessions it lost a background process of, one after the other.
const UNSURE_FOR: Duration = UNLOAD_IDLE_AFTER.saturating_mul(2);

/// Whether `id` is written as every Rho writes the ids of its sessions.
fn is_an_id(id: &wire::SessionId) -> bool {
    Uuid::try_parse(id.as_str()).is_ok_and(|uuid| uuid.to_string() == id.as_str())
}

/// What one look came to.
#[derive(Debug, PartialEq, Eq)]
enum Looked {
    Goes,
    /// This turn ended, and more of the work runs.
    GoesOnAfter(String),
    /// Over like this, unless more of the work was cut off, unseen or not, and
    /// that machine's Rho still wakes the session.
    Unsure(WorkEnd),
    Over(WorkEnd),
}

/// Where the last look at some work left off.
#[derive(Default)]
struct LastLook {
    cursor: Option<String>,
    stream: Option<StreamId>,
}

impl LastLook {
    /// What `look` says of the work, as [`judged`] has it.
    fn then(&mut self, look: Look, went_on_after: Option<&str>) -> Looked {
        let is_same_stream = self.stream.as_ref() == Some(&look.stream);
        let seen = match judged(&look.at, went_on_after) {
            // More may have run on after that turn, and been cut off unseen.
            // A cancelled session is never woken.
            Looked::Over(end) if !is_same_stream && look.at.state != JobState::Cancelled => {
                Looked::Unsure(end)
            }
            seen => seen,
        };
        self.stream = Some(look.stream);
        // Its cursor is past the end it found, which the next look has to
        // read again if this one isn't sure of it.
        if !matches!(seen, Looked::Unsure(_)) {
            self.cursor = look.at.cursor;
        }
        seen
    }
}

/// Since when each look has found an end it is not sure of.
#[derive(Default)]
struct Unsure(Option<Instant>);

impl Unsure {
    /// The end that `looked` is, once it counts. `None` for a machine that
    /// can't be looked at: it can't wake anything meanwhile either.
    fn end(&mut self, looked: Option<Looked>, now: Instant) -> Option<WorkEnd> {
        match looked {
            Some(Looked::Over(end)) => Some(end),
            Some(Looked::Unsure(end)) => {
                let since = *self.0.get_or_insert(now);
                (now.duration_since(since) >= UNSURE_FOR).then_some(end)
            }
            Some(Looked::Goes | Looked::GoesOnAfter(_)) | None => {
                self.0 = None;
                None
            }
        }
    }
}

fn unanswered(why: NoAnswer, machine: &DaemonIdentity) -> NotOpened {
    let said = format!("{}.", refused(why.clone(), &machine.name));
    match why {
        NoAnswer::Away | NoAnswer::TimedOut => {
            NotOpened::Later(RpcError::new(ErrorCode::SessionOpenFailed, said))
        }
        NoAnswer::Refused(reason) => {
            NotOpened::failed(said_there(machine, &reason, &machine_name()))
        }
        NoAnswer::Unlinked | NoAnswer::TooOld => NotOpened::failed(said),
    }
}

impl Sessions {
    /// Whether `id`, a linked machine's word for the session it opened for
    /// work, names nothing here: the record and this machine's sessions are
    /// found by the id alone.
    pub(super) async fn is_nothing_here(&self, id: &wire::SessionId) -> bool {
        let Ok(here) = parse_session(id) else {
            return false;
        };
        is_an_id(id)
            && !self.bots.claims_session(id.as_str())
            && !self.loaded().contains_key(&here)
            && self.jobs.session_job(&here) == SessionJob::New
            && self.is_saved(&here).await.is_ok_and(|is_saved| !is_saved)
    }

    /// As [`Self::open_work`], on a linked machine.
    pub(super) async fn open_work_there(
        &self,
        chat: &LoadedSession,
        work: &Work,
        there: &There,
    ) -> Result<wire::SessionId, NotOpened> {
        let machine = &there.machine;
        let reach = MeshReach::get();
        let reach = reach.ok_or_else(|| unanswered(NoAnswer::Away, machine))?;
        let link = link_for_work(there, &work.folder, work.mode).await;
        let link = link.map_err(|why| match why {
            NoStart::NoAnswer(why) => unanswered(why, machine),
            NoStart::FolderElse => NotOpened::FolderElse,
            NoStart::NotThere(why) => NotOpened::failed(format!("{why}.")),
        })?;
        let mode = work.mode.into();
        let mut query = SessionNewQuery::from(SessionNewParams {
            cwd: work.folder.clone(),
            environment: ClientEnvironment::default(),
            agent: None,
            setup: SessionSetup {
                idle_wake: IdleWake::Turn,
                ..SessionSetup::default()
            },
            parent: None,
            grant: Some(at_most(work.mode).into()),
            worktree: true,
        });
        query.permission_mode = Some(mode);
        let parent = session_to_wire(chat.id.clone());
        let starter = SessionAddress::new(reach.this.identity().id, parent.clone());
        let query = query.started_by(starter);
        // Should this Rho end before it saves the answer, the question is open
        // again, and this is what tells of the session left there. It does
        // nothing by itself, and that Rho drops it once it was idle.
        tracing::info!(machine = %machine.name, chat = %chat.id, folder = ?work.folder, "asking a linked machine for a session for approved work");
        // Without a limit, as every start on a linked machine: a worktree may
        // take a while, and a link that ends ends the wait.
        let opened = link.client.request::<SessionNewQueried>(&query).await;
        let opened = opened.map_err(|error| match error {
            ClientError::Rpc { error, .. } => {
                tracing::warn!(%error, machine = %machine.name, "a linked machine opened no session for the bot's work");
                let why = said_there(machine, &error.message, &machine_name());
                match cannot_open(&error) {
                    true => NotOpened::failed(why),
                    false => NotOpened::Later(RpcError::new(ErrorCode::SessionOpenFailed, why)),
                }
            }
            _ => unanswered(NoAnswer::Away, machine),
        })?;
        if !self.is_nothing_here(&opened.session).await {
            tracing::warn!(session = ?opened.session, machine = %machine.name, "a linked machine gave the bot's work the id of something here, or none");
            return Err(NotOpened::failed(format!(
                "{} could not open a session for this. The log says why.",
                machine.name
            )));
        }
        // It resolved the folder once more, and nothing was told to run yet.
        let origin = opened.worktree.map(|worktree| worktree.origin);
        if origin.as_deref() != Some(&*work.folder) {
            // That Rho drops it once it was idle: a link deletes nothing.
            tracing::warn!(session = %opened.session, machine = %machine.name, ?origin, "a linked machine opened the bot's work in another folder, so it is told nothing");
            return Err(NotOpened::FolderElse);
        }
        if opened.options.permission_mode.current != mode {
            tracing::warn!(session = %opened.session, machine = %machine.name, "a linked machine opened the bot's work in another mode, so it is told nothing");
            return Err(NotOpened::failed(format!(
                "{} would run this in another mode by now.",
                machine.name
            )));
        }
        tracing::info!(session = %opened.session, machine = %machine.name, "a linked machine opened a session for approved work");
        reach.children.started(RemoteChild {
            address: SessionAddress::new(machine.id.clone(), opened.session.clone()),
            machine: machine.name.clone(),
            starter: ChildStarter::Session {
                parent,
                parent_workspace: chat.workspace.clone(),
            },
            cwd: work.folder.clone(),
            title: None,
            state: None,
            updated_at: unix_ms() / 1000,
            job: None,
            detached_since: None,
        });
        Ok(opened.session)
    }

    /// Has the work of `session` on `machine` begin, and resolves once nothing
    /// of it runs any more, or the daemon stops. Returns how it
    /// ended.
    pub(super) async fn work_ended_there(
        &self,
        bot: &Bots,
        machine: &DaemonIdentity,
        session: &str,
    ) -> WorkEnd {
        let mut last = LastLook::default();
        let mut unsure = Unsure::default();
        loop {
            let looked = self.look_there(bot, machine, session, &mut last).await;
            // It is off, or away for now: its work isn't lost.
            let looked = looked.inspect_err(|error| {
                tracing::info!(session, machine = %machine.name, %error, "could not look at the bot's work");
            });
            if let Some(end) = unsure.end(looked.ok(), Instant::now()) {
                return end;
            }
            tokio::select! {
                () = self.stopping.cancelled() => return WorkEnd::Stopped(WorkStop::Unknown),
                () = tokio::time::sleep(LOOK_EVERY) => {}
                () = access_lost(bot, session) => {}
            }
        }
    }

    /// The work of `session` went with its channel: one that waits on `machine`
    /// for its turn to begin isn't to.
    async fn call_off(&self, machine: &DaemonIdentity, session: &str) -> Result<Looked, String> {
        let link = match link_to(&machine.id) {
            Ok(link) => link,
            Err(NoAnswer::Unlinked | NoAnswer::TooOld) => {
                return Ok(Looked::Over(WorkEnd::Stopped(WorkStop::Unknown)))
            }
            Err(why) => return Err(refused(why, &machine.name).to_string()),
        };
        let id = wire::SessionId::new(session);
        match look(machine.name.clone(), link.clone(), id, /*after*/ None).await {
            Ok(look) if waits_to_begin(&look) => {
                cancel_there(&link, session).await?;
            }
            Ok(_) => {}
            Err(error) if error.is_unknown_session() => {}
            Err(error) => return Err(error.to_string()),
        }
        Ok(Looked::Over(WorkEnd::Stopped(WorkStop::Unknown)))
    }

    async fn look_there(
        &self,
        bot: &Bots,
        machine: &DaemonIdentity,
        session: &str,
        last: &mut LastLook,
    ) -> Result<Looked, String> {
        let Ok(on) = bot.work_of(session) else {
            return self.call_off(machine, session).await;
        };
        let link = match link_to(&machine.id) {
            Ok(link) => link,
            // It never had the task, and it may stay so for good.
            Err(why @ (NoAnswer::Unlinked | NoAnswer::TooOld)) if on.told == Told::Not => {
                let why = format!("{}.", refused(why, &machine.name));
                return Ok(Looked::Over(WorkEnd::NotStarted(why)));
            }
            Err(NoAnswer::Unlinked) => {
                return Ok(Looked::Over(WorkEnd::Stopped(WorkStop::Unknown)))
            }
            Err(why) => return Err(refused(why, &machine.name).to_string()),
        };
        let id = wire::SessionId::new(session);
        let look_from = |cursor| look(machine.name.clone(), link.clone(), id.clone(), cursor);
        if on.told != Told::Yes {
            let look = match look_from(/*cursor*/ None).await {
                Ok(look) => look,
                Err(error) if error.is_unknown_session() => {
                    return match on.told {
                        // That Rho restarted before it was told anything.
                        Told::Not => self
                            .open_work_again(bot, session)
                            .await
                            .map(|()| Looked::Over(WorkEnd::Stopped(WorkStop::Unknown)))
                            .map_err(|error| error.to_string()),
                        // It may have run there, and been deleted since.
                        Told::Sending => Ok(Looked::Over(WorkEnd::Unknown)),
                        Told::Yes => Ok(Looked::Over(WorkEnd::Stopped(WorkStop::Unknown))),
                    };
                }
                Err(error) => return Err(error.to_string()),
            };
            if look.person_wrote {
                return Ok(taken_over(bot, session));
            }
            if on.told == Told::Sending {
                if look.at.turn.is_none() {
                    return Ok(Looked::Over(WorkEnd::Unknown));
                }
            } else {
                if look.at.turn.is_none() {
                    if let Some(end) = no_longer_there(bot, &on.work, session).await? {
                        return Ok(Looked::Over(end));
                    }
                }
                let first = bot.first_message(session);
                // From here on it may run there, whatever this Rho still hears.
                let first = first.and_then(|first| bot.telling_work(session).map(|()| first));
                let first = match first {
                    Ok(first) => first,
                    Err(why) => return Ok(Looked::Over(WorkEnd::no_longer(&why))),
                };
                let query = first_prompt(session, on.work.mode, first.work);
                match link.client.request::<SessionPromptQueried>(&query).await {
                    Ok(_) => {}
                    Err(ClientError::Rpc { error, .. }) if cannot_open(&error) => {
                        // Its person may have been first by a moment.
                        let look = look_from(/*cursor*/ None)
                            .await
                            .map_err(|error| error.to_string())?;
                        if look.person_wrote {
                            return Ok(taken_over(bot, session));
                        }
                        tracing::warn!(session, %error, "a linked machine refused the bot's work");
                        let why = said_there(machine, &error.message, &machine_name());
                        return Ok(Looked::Over(WorkEnd::NotStarted(why)));
                    }
                    Err(error) => return Err(error.to_string()),
                }
            }
            bot.work_began(session);
        }
        let look = match look_from(last.cursor.as_deref()).await {
            Ok(look) => look,
            Err(error) if error.is_unknown_session() => {
                return Ok(Looked::Over(WorkEnd::Stopped(WorkStop::Unknown)))
            }
            Err(error) => return Err(error.to_string()),
        };
        if look.person_wrote {
            return Ok(taken_over(bot, session));
        }
        if let (JobState::Queued, Err(why)) = (look.at.state, bot.still_allowed(session)) {
            // Work that began goes on, so this one looks at all of it.
            let whole = look_from(/*cursor*/ None)
                .await
                .map_err(|error| error.to_string())?;
            if waits_to_begin(&whole) {
                cancel_there(&link, session).await?;
                return Ok(Looked::Over(WorkEnd::no_longer(&why)));
            }
        }
        // Each turn, as that machine may start another for what it waits on.
        if on.stop && look.at.state.in_progress() {
            cancel_there(&link, session).await?;
        }
        if let Some(reach) = MeshReach::get() {
            let heard = Heard {
                machine: None,
                title: None,
                state: Some(look.at.state),
            };
            let address = SessionAddress::new(machine.id.clone(), id);
            reach.children.heard(&address, heard);
        }
        let seen = last.then(look, on.went_on_after.as_deref());
        if let Looked::GoesOnAfter(turn) = &seen {
            bot.work_goes_on_after(session, turn.clone());
        }
        Ok(seen)
    }
}

/// What `at` says of the work. `went_on_after` is the turn that ended last
/// while more of the work ran: if nothing runs now and there is no later one,
/// the rest was cut off, by that machine's Rho as it stopped or by a client,
/// and how that turn ended doesn't say why.
fn judged(at: &WaitResult, went_on_after: Option<&str>) -> Looked {
    if at.state.in_progress() {
        return Looked::Goes;
    }
    // `done` counts a wait for a person, which is no end here.
    let is_over = at.done && at.inputs.is_empty();
    let turn = at.turn.as_ref().map(ToString::to_string);
    let is_old = turn.is_some() && turn.as_deref() == went_on_after;
    match (is_over, turn) {
        (true, _) if at.state == JobState::Interrupted => {
            Looked::Unsure(WorkEnd::Stopped(WorkStop::Interrupted))
        }
        (true, _) if is_old => Looked::Unsure(WorkEnd::Stopped(WorkStop::Unknown)),
        (true, _) => Looked::Over(
            at.outcome
                .clone()
                .map_or(WorkEnd::Stopped(WorkStop::Unknown), WorkEnd::from),
        ),
        (false, Some(turn)) if at.outcome.is_some() && !is_old => Looked::GoesOnAfter(turn),
        (false, _) => Looked::Goes,
    }
}

/// The person wrote in `session`: the work is theirs from now on, and nobody
/// else hears how it ends.
fn taken_over(bot: &Bots, session: &str) -> Looked {
    bot.person_wrote_in(session);
    Looked::Over(WorkEnd::Stopped(WorkStop::Unknown))
}

/// Whether the first turn of the session waits for others to end, as a `look`
/// from its start has it.
fn waits_to_begin(look: &Look) -> bool {
    look.at.state == JobState::Queued && !look.has_begun
}

async fn cancel_there(link: &PeerLink, session: &str) -> Result<(), String> {
    let params = SessionCancelParams {
        session: wire::SessionId::new(session),
    };
    let cancelled = link.client.request::<SessionCancel>(&params).await;
    cancelled.map(drop).map_err(|error| error.to_string())
}

/// Resolves once whoever asked for the work of `session` may start none any
/// more, or it is to stop; never if that was so before.
async fn access_lost(bot: &Bots, session: &str) {
    if bot.still_allowed(session).is_err() {
        return std::future::pending().await;
    }
    loop {
        let changed = bot.changed();
        tokio::pin!(changed);
        // Before the look, so no change after it is missed.
        if bot.still_allowed(session).is_err() {
            return;
        }
        changed.await;
    }
}

/// The end of `work` of `session`, which has not been told it, if it may not
/// start any more, by this machine or by the linked one.
async fn no_longer_there(
    bot: &Bots,
    work: &Work,
    session: &str,
) -> Result<Option<WorkEnd>, String> {
    let Some(there) = &work.there else {
        return Ok(None);
    };
    let end = match link_for_work(there, &work.folder, work.mode).await {
        // Last, as that machine may have taken its time.
        Ok(_) => match bot.may_still_start(session).await {
            Ok(()) => return Ok(None),
            Err(why) => WorkEnd::no_longer(&why),
        },
        Err(NoStart::NoAnswer(why)) => return Err(refused(why, &there.machine.name).to_string()),
        Err(NoStart::FolderElse) => WorkEnd::no_longer(&Refused::Folder(FOLDER_ELSE.to_owned())),
        Err(NoStart::NotThere(why)) => WorkEnd::NotStarted(format!("{why}.")),
    };
    Ok(Some(end))
}

/// The prompt that tells `session` its work, which that machine words itself.
/// It is refused if the session runs in more than the approved `mode` by now.
fn first_prompt(session: &str, mode: PermissionMode, work: BotWorkFor) -> SessionPromptQuery {
    SessionPromptQuery::new(SessionPromptParams {
        session: wire::SessionId::new(session),
        content: Vec::new(),
        timeout_ms: None,
        environment: ClientEnvironment::default(),
        grant: Some(at_most(mode).into()),
        idempotency_key: Some(IdempotencyKey::new(session)),
        author: PromptAuthor::Person,
    })
    .for_bot(work)
}

/// What a session that does work in `mode` is started and told it with.
pub(super) fn at_most(mode: PermissionMode) -> CallerContext {
    CallerContext {
        depth: 1,
        scope: Scope {
            max_mode: Some(ModeCap(mode)),
            ..Scope::FULL
        },
    }
}

#[cfg(test)]
#[path = "bot_work_there_tests.rs"]
mod tests;
