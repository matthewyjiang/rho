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
    methods::{SessionNewQueried, SessionPromptQueried},
    ClientEnvironment, ClientError, DaemonIdentity, ErrorCode, IdempotencyKey, IdleWake, JobState,
    PromptAuthor, RpcError, SessionAddress, SessionNewParams, SessionNewQuery, SessionPromptParams,
    SessionPromptQuery, SessionSetup, StreamId,
};

use super::{
    bot_work::{answered, NotOpened, WorkEnd},
    reopen::parse_session,
    unattended::cannot_open,
    unload::UNLOAD_IDLE_AFTER,
    LoadedSession, Sessions,
};
use tokio::time::Instant;
use uuid::Uuid;

use crate::{
    app::{
        bot::{link_for_work, link_to, refused, said_there, Bots, NoAnswer, NoStart, There, Work},
        daemon_host::{jobs::SessionJob, wire::session_to_wire},
        daemon_http::device_pair::machine_name,
        mesh::{
            children::{ChildStarter, Heard, RemoteChild},
            reach::MeshReach,
        },
        pull_requests::unix_ms,
        session_control::{look, Look, WaitResult},
    },
    caller_context::{CallerContext, ModeCap, Scope},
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
    pub(super) async fn is_nothing_here(&self, bot: &Bots, id: &wire::SessionId) -> bool {
        let Ok(here) = parse_session(id) else {
            return false;
        };
        is_an_id(id)
            && !bot.has_work_of(id.as_str())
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
        let link = link_for_work(there, &work.folder).await;
        let link = link.map_err(|why| match why {
            NoStart::NoAnswer(why) => unanswered(why, machine),
            NoStart::FolderElse => NotOpened::FolderElse,
            NoStart::NotThere(why) => NotOpened::failed(format!("{why}.")),
        })?;
        let mode = work.mode.into();
        let grant = CallerContext {
            depth: 1,
            scope: Scope {
                max_mode: Some(ModeCap(work.mode)),
                ..Scope::FULL
            },
        };
        let mut query = SessionNewQuery::from(SessionNewParams {
            cwd: work.folder.clone(),
            environment: ClientEnvironment::default(),
            agent: None,
            setup: SessionSetup {
                idle_wake: IdleWake::Turn,
                ..SessionSetup::default()
            },
            parent: None,
            grant: Some(grant.into()),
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
        let bot = self.bot().map_err(NotOpened::Failed)?;
        if !self.is_nothing_here(bot, &opened.session).await {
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
                () = self.stopping.cancelled() => return WorkEnd::Stopped,
                () = tokio::time::sleep(LOOK_EVERY) => {}
            }
        }
    }

    async fn look_there(
        &self,
        bot: &Bots,
        machine: &DaemonIdentity,
        session: &str,
        last: &mut LastLook,
    ) -> Result<Looked, String> {
        // Its person took it over.
        let Ok(on) = bot.work_of(session) else {
            return Ok(Looked::Over(WorkEnd::Stopped));
        };
        let link = match link_to(&machine.id) {
            Ok(link) => link,
            // As far as this Rho knows it never had the task, and it may stay
            // so for good.
            Err(why @ (NoAnswer::Unlinked | NoAnswer::TooOld)) if !on.begun => {
                let why = format!("{}.", refused(why, &machine.name));
                return Ok(Looked::Over(WorkEnd::NotStarted(why)));
            }
            Err(NoAnswer::Unlinked) => return Ok(Looked::Over(WorkEnd::Stopped)),
            Err(why) => return Err(refused(why, &machine.name).to_string()),
        };
        let id = wire::SessionId::new(session);
        let look_from = |cursor| look(machine.name.clone(), link.clone(), id.clone(), cursor);
        if !on.begun {
            // Its person may have written there while the task was held up.
            match look_from(None).await {
                Ok(look) if look.person_wrote => return Ok(taken_over(bot, session)),
                Ok(_) => {}
                // As the task will hear, too.
                Err(error) if error.is_unknown_session() => {}
                Err(error) => return Err(error.to_string()),
            }
            match begin_there(bot, &link.client, session).await {
                Ok(()) => bot.work_began(session),
                // That Rho restarted before it was told anything.
                Err(error) if error.error_code() == Some(ErrorCode::SessionNotFound) => {
                    let again = self.open_work_again(bot, session).await;
                    return again
                        .map(|()| Looked::Over(WorkEnd::Stopped))
                        .map_err(|error| error.to_string());
                }
                Err(ClientError::Rpc { error, .. }) if cannot_open(&error) => {
                    tracing::warn!(session, %error, "a linked machine refused the bot's work");
                    let why = said_there(machine, &error.message, &machine_name());
                    return Ok(Looked::Over(WorkEnd::NotStarted(why)));
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        let look = match look_from(last.cursor.as_deref()).await {
            Ok(look) => look,
            Err(error) if error.is_unknown_session() => return Ok(Looked::Over(WorkEnd::Stopped)),
            Err(error) => return Err(error.to_string()),
        };
        if look.person_wrote {
            return Ok(taken_over(bot, session));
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
/// the rest was stopped with that machine's Rho.
fn judged(at: &WaitResult, went_on_after: Option<&str>) -> Looked {
    if at.state.in_progress() {
        return Looked::Goes;
    }
    // `done` counts a wait for a person, which is no end here.
    let is_over = at.done && at.inputs.is_empty();
    let turn = at.turn.as_ref().map(ToString::to_string);
    let is_old = turn.is_some() && turn.as_deref() == went_on_after;
    match (is_over, turn) {
        (true, _) if is_old || at.state == JobState::Interrupted => {
            Looked::Unsure(WorkEnd::Stopped)
        }
        (true, _) => Looked::Over(at.outcome.clone().and_then(answered).into()),
        (false, Some(turn)) if at.outcome.is_some() && !is_old => Looked::GoesOnAfter(turn),
        (false, _) => Looked::Goes,
    }
}

/// The person wrote in `session`: the work is theirs from now on, and nobody
/// else hears how it ends.
fn taken_over(bot: &Bots, session: &str) -> Looked {
    bot.person_wrote_in(session);
    Looked::Over(WorkEnd::Stopped)
}

/// Tells `session` its work, once however often it is sent.
async fn begin_there(
    bot: &Bots,
    client: &rho_protocol::Client,
    session: &str,
) -> Result<(), ClientError> {
    let Ok(first) = bot.first_message(session) else {
        return Ok(());
    };
    let query = SessionPromptQuery::new(SessionPromptParams {
        session: wire::SessionId::new(session),
        content: vec![wire::ContentBlock::Text { text: first.prompt }],
        timeout_ms: None,
        environment: ClientEnvironment::default(),
        grant: None,
        idempotency_key: Some(IdempotencyKey::new(session)),
        author: PromptAuthor::Person,
    });
    let query = query.for_bot(first.work);
    client
        .request::<SessionPromptQueried>(&query)
        .await
        .map(drop)
}

#[cfg(test)]
#[path = "bot_work_there_tests.rs"]
mod tests;
