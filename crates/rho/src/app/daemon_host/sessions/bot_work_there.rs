//! The work of the bot on a linked machine (see `bot_work`): its session is
//! that machine's, started over the link as the private chat's own would be.
//! This one looks at it from time to time until nothing of it runs, so it
//! holds nobody else's reading up, and a machine that is off for a while, or
//! a restart of this one, loses nothing.
//!
//! Nothing there goes on by itself once that machine's Rho restarted, so such
//! work reads as stopped.

use std::time::Duration;

use rho_protocol::{
    self as wire,
    methods::{SessionNewQueried, SessionPromptQueried},
    ClientEnvironment, ClientError, DaemonIdentity, ErrorCode, IdempotencyKey, IdleWake,
    PromptAuthor, RpcError, SessionAddress, SessionNewParams, SessionNewQuery, SessionPromptParams,
    SessionPromptQuery, SessionSetup,
};

use super::{bot_work::answered, LoadedSession, Sessions};
use crate::{
    app::{
        bot::{answering_link_to, link_to, refused, Bots, NoAnswer, There, Work},
        daemon_host::wire::session_to_wire,
        mesh::{
            children::{ChildStarter, Heard, RemoteChild},
            reach::MeshReach,
        },
        pull_requests::unix_ms,
        session_control::{look, WaitResult},
    },
    caller_context::{CallerContext, ModeCap, Scope},
};

/// The wait between two looks: one small call each, and an end is news to
/// people who waited for minutes.
const LOOK_EVERY: Duration = Duration::from_secs(10);

/// What one look came to.
#[derive(Debug, PartialEq, Eq)]
enum Looked {
    Goes,
    /// This turn ended, and more of the work runs.
    GoesOnAfter(String),
    /// With this answer, if any.
    Over(Option<String>),
}

fn failed(why: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::SessionOpenFailed, why)
}

fn unanswered(why: NoAnswer, machine: &DaemonIdentity) -> RpcError {
    failed(format!("{}.", refused(why, &machine.name)))
}

impl Sessions {
    /// As [`Self::open_work`], on a linked machine.
    pub(super) async fn open_work_there(
        &self,
        chat: &LoadedSession,
        work: &Work,
        There { machine, .. }: &There,
    ) -> Result<wire::SessionId, RpcError> {
        let reach = MeshReach::get();
        let reach = reach.ok_or_else(|| unanswered(NoAnswer::Away, machine))?;
        let link = answering_link_to(&machine.id).await;
        let link = link.map_err(|why| unanswered(why, machine))?;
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
        // Without a limit, as every start on a linked machine: a worktree may
        // take a while, and a link that ends ends the wait.
        let opened = link.client.request::<SessionNewQueried>(&query).await;
        let opened = opened.map_err(|error| match error {
            ClientError::Rpc { error, .. } => {
                tracing::warn!(%error, machine = %machine.name, "a linked machine opened no session for the bot's work");
                failed(format!("{} could not open a session for this. The log says why.", machine.name))
            }
            _ => unanswered(NoAnswer::Away, machine),
        })?;
        if opened.options.permission_mode.current != mode {
            return Err(failed(format!(
                "{} would run this in another mode by now.",
                machine.name
            )));
        }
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
    /// of it runs any more, or the daemon stops. Returns its last answer.
    pub(super) async fn work_ended_there(
        &self,
        bot: &Bots,
        machine: &DaemonIdentity,
        session: &str,
    ) -> Option<String> {
        let mut after = None;
        loop {
            match self.look_there(bot, machine, session, &mut after).await {
                Ok(Looked::Over(answer)) => return answer,
                Ok(Looked::Goes | Looked::GoesOnAfter(_)) => {}
                // It is off, or away for now: its work isn't lost.
                Err(error) => {
                    tracing::info!(session, machine = %machine.name, %error, "could not look at the bot's work");
                }
            }
            tokio::select! {
                () = self.stopping.cancelled() => return None,
                () = tokio::time::sleep(LOOK_EVERY) => {}
            }
        }
    }

    async fn look_there(
        &self,
        bot: &Bots,
        machine: &DaemonIdentity,
        session: &str,
        after: &mut Option<String>,
    ) -> Result<Looked, String> {
        // Its person took it over.
        let Ok(on) = bot.work_of(session) else {
            return Ok(Looked::Over(None));
        };
        let link = match link_to(&machine.id) {
            Ok(link) => link,
            Err(NoAnswer::Unlinked) => return Ok(Looked::Over(None)),
            Err(why) => return Err(refused(why, &machine.name).to_string()),
        };
        if !on.begun {
            let begun = begin_there(bot, &link.client, session).await;
            match begun.map_err(|error| (error.error_code(), error)) {
                Ok(()) => bot.work_began(session),
                // That Rho restarted before it was told anything.
                Err((Some(ErrorCode::SessionNotFound), _)) => {
                    let again = self.open_work_again(bot, session).await;
                    return again
                        .map(|()| Looked::Over(None))
                        .map_err(|error| error.to_string());
                }
                Err((Some(_), error)) => {
                    tracing::warn!(session, %error, "a linked machine refused the bot's work");
                    return Ok(Looked::Over(None));
                }
                Err((None, error)) => return Err(error.to_string()),
            }
        }
        let id = wire::SessionId::new(session);
        let looked = look(machine.name.clone(), link, id.clone(), after.as_deref()).await;
        let look = match looked {
            Ok(look) => look,
            Err(error) if error.is_unknown_session() => return Ok(Looked::Over(None)),
            Err(error) => return Err(error.to_string()),
        };
        if look.person_wrote {
            bot.person_wrote_in(session);
            return Ok(Looked::Over(None));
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
        let seen = judged(&look.at, on.went_on_after.as_deref());
        if let Looked::GoesOnAfter(turn) = &seen {
            bot.work_goes_on_after(session, turn.clone());
        }
        *after = look.at.cursor;
        Ok(seen)
    }
}

/// What `at` says of the work. `went_on_after` is the turn that ended last
/// while more of the work ran: if nothing runs now and there is no later one,
/// the rest was stopped with that machine's Rho.
fn judged(at: &WaitResult, went_on_after: Option<&str>) -> Looked {
    // `done` counts a wait for a person, which is no end here.
    if at.state.in_progress() || !at.inputs.is_empty() {
        return Looked::Goes;
    }
    let turn = at.turn.as_ref().map(ToString::to_string);
    let is_old = turn.is_some() && turn.as_deref() == went_on_after;
    match (at.done, turn) {
        (true, _) if is_old => Looked::Over(None),
        (true, _) => Looked::Over(at.outcome.clone().and_then(answered)),
        (false, Some(turn)) if at.outcome.is_some() && !is_old => Looked::GoesOnAfter(turn),
        (false, _) => Looked::Goes,
    }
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
