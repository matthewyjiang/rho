//! A `model` change that moves a loaded session between Rho's loop and an
//! agent of another runtime in place: same id, file, job and clients (design
//! §3.1). The way from Claude Code to Rho's loop is `runtime_return.rs`'s.
//! The model that ran the session hands the conversation off,
//! as for a model switch (`configure_handoff.rs`), into a handoff node whose
//! side moves the session's turns to the other runtime
//! (`session/engine_change.rs`); the daemon then reopens the session, which
//! now opens on that runtime, and its clients attach again to the reopened
//! one. The session keeps its agent there, with its instructions and tools,
//! or is refused; the runtime's own agent takes over only from rho's plain
//! one (`open_agent::bind_switched_agent`).
//!
//! The sessions it started work on: what they tell it and ask it moves to the
//! reopened session (`peer_links.rs`). From the request on no turn starts on
//! the session, and prompts wait in its queue, which outlives the reopen.
//!
//! A turn that only waits to send a request again makes way for the switch,
//! and goes on where that leaves the session (`make_way.rs`).
//!
//! Everything that refuses the switch is checked before anything changes,
//! and what the turn under way can't change as the request arrives
//! ([`Sessions::can_ever_switch`]).
//! Commit order, so a restart at any point converges (§3.4): the agent's
//! folder is readied first, then the handoff's node saved, then the session
//! reopened. A restart before the node finds the session on Rho's loop,
//! where the change may be sent again; one after it reopens the session on
//! the agent, where the same change only picks the agent's model.

use std::{path::PathBuf, sync::Arc};

use rho_protocol::{self as wire, ErrorCode, HandoffSide, PermissionModeChange, RpcError};
use tokio::sync::OwnedMutexGuard;

use super::{
    acp_turns::{self, settings, Opener, StartedAs},
    agent_fit::RhoOnly,
    engine::Engine,
    grant::OpenWith,
    kept_loaded::KeptBy,
    open_agent::bind_switched_agent,
    open_failed::{labels, mode_unsupported},
    reopen::FirstTurn,
    setup::{Base, Setup},
    stopping, Held, LoadedSession, Sessions,
};
use crate::app::daemon_host::{jobs::SessionJob, runtimes};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::{
    acp_runtime::person::Attendance, cli_runtime::CliPrompt, permission::PermissionMode,
};
use rho_sessions::{
    agent::StarterHears,
    app::{
        agent_binding::ExternalAgent, background_delivery::CountedWork,
        session_runtime::SessionRuntime,
    },
    caller_context::CallerContext,
    display_transcript::side_label,
    hooks::Presence,
    session::{tree::HandoffAgent, Session as StoredSession},
};

/// What a session an agent of another runtime can run brings to the
/// switch, once [`Sessions::switchable`] found nothing refuses it.
struct Switchable {
    /// The session's file, which nothing may hold as the session reopens.
    stored: StoredSession,
    /// The session's folder, which keeps the agent's files.
    folder: PathBuf,
    /// Whether another session started it through session control.
    started: bool,
}

/// The agent a switch moves a session to, ready to run it.
struct Successor {
    agent: ExternalAgent,
    /// Which one it is, as the handoff records it.
    is: HandoffAgent,
    mode_change: Option<PermissionModeChange>,
}

/// A handoff to another runtime, saved: the session reopens there.
pub(super) struct HandedOver {
    /// Where to, for people.
    pub(super) to: String,
    /// Whether what the sessions it starts open with moved too.
    pub(super) moves_children: bool,
}

/// Why [`Sessions::switchable`] found the session cannot move.
enum Unswitchable {
    /// Something about the session refuses the switch, for people.
    Refused(String),
    /// Another refusal, or reading what decides it failed.
    Failed(RpcError),
}

impl Sessions {
    /// Moves `session`, whose engine `engine` holds and on which `held`
    /// counts this change, to the runtime that runs `model`, and answers with
    /// the reopened session's options. Refused, leaving the session as it was,
    /// for what [`Self::may_switch`] and the side it leaves say.
    pub(super) async fn switch_runtime(
        &self,
        session: &Arc<LoadedSession>,
        mut engine: OwnedMutexGuard<Option<Engine>>,
        held: Held,
        (model, auth): (&wire::ModelRef, Option<&str>),
    ) -> Result<wire::SessionOptions, RpcError> {
        let to = runtimes::model_runtime(model);
        self.may_switch(session, to)?;
        // The hold the change was counted with starts no turn behind it, and
        // those before it are done.
        if matches!(self.jobs.session_job(&session.id), SessionJob::Busy(_)) {
            return Err(could_not_switch(
                to,
                ErrorCode::InvalidParams,
                "a run of it is under way; switch once it has ended",
            ));
        }
        // The grant the reopen opens it under.
        let grant = self
            .jobs
            .grant_of(&session.job)
            .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "the session's job is gone"))?;
        let HandedOver {
            to: to_label,
            moves_children,
        } = match engine.as_mut() {
            Some(Engine::Rho(runtime)) => {
                self.hand_off_to_agent(session, runtime, (to, model), &grant)
                    .await?
            }
            Some(Engine::Acp(turns)) => self.hand_off_to_rho(session, turns, (model, auth)).await?,
            // Only the daemon's stop takes the runtime of a session in use.
            None => return Err(stopping()),
        };
        let options = self
            .reopen_switched(session, engine, held, grant)
            .await
            .map_err(|error| RpcError {
                message: format!(
                    "handed off to {to_label}, but could not open the session on it: {}",
                    error.message
                ),
                ..error
            })?;
        if moves_children {
            // Loaded sessions that follow its choice hear of it.
            let _change = self.choices.changes.lock().await;
            if let Err(error) = self.republish_choices().await {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::runtime_switch",
                    session = %session.id,
                    error = error.message,
                    "could not refresh the child settings of the sessions a switched one started"
                );
            }
        }
        Ok(options)
    }

    /// Hands `session`'s conversation off from `runtime`, Rho's loop, to the
    /// agent of runtime `to` that runs `model`, for the session to reopen
    /// there under `grant`. Refused, changing nothing, when the agent could
    /// not run it (see [`Self::switchable`]), or run it in a mode at least as
    /// strict as its own, or the session has no reply to hand off.
    async fn hand_off_to_agent(
        &self,
        session: &Arc<LoadedSession>,
        runtime: &mut SessionRuntime,
        (to, model): (AgentRuntime, &wire::ModelRef),
        grant: &CallerContext,
    ) -> Result<HandedOver, RpcError> {
        let could_not = |code, why: &str| could_not_switch(to, code, why);
        let unswitchable = |why| match why {
            Unswitchable::Refused(why) => could_not(ErrorCode::InvalidParams, &why),
            Unswitchable::Failed(error) => error,
        };
        let Switchable {
            stored,
            folder,
            started,
        } = self
            .switchable(session, runtime, to)
            .map_err(unswitchable)?;
        let Successor {
            agent,
            is,
            mode_change,
        } = self
            .agent_for(
                session,
                stored,
                runtime.permission_mode(),
                (to, model),
                |hears| acp_turns::attendance(StartedAs::of(started, hears), Opener::of(grant)),
            )
            .await
            .map_err(unswitchable)?;
        let config = session.config();
        let planned = runtime
            .runtime_handoff(
                HandoffSide::new(to.into(), Some(model.clone())),
                is,
                &config,
            )
            .await
            .map_err(|_| could_not(ErrorCode::HandoffFailed, super::turn::UNSAVED_COMPACTION))?
            .ok_or_else(|| {
                could_not(
                    ErrorCode::InvalidParams,
                    "the session has no reply to hand off yet; start a new session on it instead",
                )
            })?;
        let planned = match mode_change {
            Some(change) => planned.with_permission_mode_change(change),
            None => planned,
        };
        let to_label = side_label(&planned.handoff().to);
        let agents = folder.clone();
        let unanswered = runtime
            .unanswered_prompt()
            .and_then(|prompt| CliPrompt::from_user_input(&prompt).ok());
        let holder = Arc::clone(session);
        super::store::store_blocking("ready the agent's folder", move || {
            holder.keep_held_context_in(&agents)?;
            settings::reset(&agents, &agent, unanswered.as_ref())
        })
        .await?;
        // The other runtimes run none of rho's agents, which it may start.
        let moves_children = to == AgentRuntime::ClaudeCli;
        if moves_children {
            self.move_choice_from_rho(&session.id, to, folder).await?;
        }
        super::handoff::run_change(session, runtime, planned, &config).await?;
        Ok(HandedOver {
            to: to_label,
            moves_children,
        })
    }

    /// Refuses to move `session` to an agent of runtime `to` for what the
    /// turn under way can't change, so nobody waits for its end to hear it.
    pub(super) fn can_ever_switch(
        &self,
        session: &LoadedSession,
        to: AgentRuntime,
    ) -> Result<(), RpcError> {
        let refused = |why: &str| Err(could_not_switch(to, ErrorCode::InvalidParams, why));
        if session.runtime != AgentRuntime::Rho && to != AgentRuntime::Rho {
            return refused(&format!(
                "a session on {} moves to rho alone; switch to a model of rho's first",
                session.runtime.display_name()
            ));
        }
        if session.bot.is_some() {
            // Its own tools would come with it.
            return refused("the session is the machine's bot's, which runs on rho alone");
        }
        // What it opened with; `switchable` adds what came since.
        if let Some(why) = session.rho_only.refusal(to) {
            return refused(&why.to_string());
        }
        // As `rho/session/new` refuses an agent session, from the
        // environment the reopen opens it in.
        match runtimes::unavailable(to, &session.environment.current()) {
            Some(why) => refused(&why),
            None => Ok(()),
        }
    }

    /// Refuses to move `session` to an agent of runtime `to`, as it is now
    /// and as far as it shows without the session's runtime, which a turn
    /// holds.
    pub(super) fn may_switch(
        &self,
        session: &LoadedSession,
        to: AgentRuntime,
    ) -> Result<(), RpcError> {
        self.can_ever_switch(session, to)?;
        let refused = |why: &str| Err(could_not_switch(to, ErrorCode::InvalidParams, why));
        // They live in the old engine, which the switch ends.
        if let Some(runs) = self.jobs.runs_of(&session.id).listed() {
            return refused(&format!(
                "it still runs {runs}; switch once that has ended, or stop it first"
            ));
        }
        session.word_keeps().try_for_each(|word| match word {
            // It moves with the session (see `peer_links`), to an agent that
            // is served the tools that hear it.
            KeptBy::AwaitedWord if to == AgentRuntime::Devin => refused(
                "it waits to hear from a session it started or prompted, which Devin can't; switch once it has",
            ),
            KeptBy::OwnQuestion => {
                refused("it waits for the answer to a question it asked; answer it, then switch")
            }
            KeptBy::BotApproval => {
                refused("it waits for an approval the bot asked for; answer it, then switch")
            }
            // They move with it too.
            KeptBy::AwaitedWord | KeptBy::OwedWord => Ok(()),
            // None is word it waits on: a turn or a change runs first, its
            // background work is `switchable`'s to judge, and its queue and
            // clients outlive the reopen.
            KeptBy::Turn
            | KeptBy::Hold
            | KeptBy::Guest
            | KeptBy::BackgroundWork
            | KeptBy::RuntimeInUse
            | KeptBy::Queue
            | KeptBy::Client
            | KeptBy::QuietCompaction => Ok(()),
        })
    }

    /// What `session`, which `runtime` runs, brings to a switch to the agent
    /// of runtime `to`, or why it cannot move: it is not saved in a
    /// folder of its own, it holds what that agent does not take, as an open
    /// on such an agent refuses, or background work it started is not
    /// done, which the agent could not take over.
    fn switchable(
        &self,
        session: &LoadedSession,
        runtime: &SessionRuntime,
        to: AgentRuntime,
    ) -> Result<Switchable, Unswitchable> {
        let refused = |why: &str| Err(Unswitchable::Refused(why.to_owned()));
        let Some(stored) = runtime.saved_file() else {
            return refused("the session is not saved yet; prompt it first");
        };
        // As the reopen that follows resolves it, from the session's file
        // and what its client opened it with.
        let setup = Setup::resolve(&session.setup, &session.workspace, Base::Reopened(stored))
            .map_err(Unswitchable::Failed)?;
        if let Some(why) = RhoOnly::of(&setup).refusal(to) {
            return refused(&why.to_string());
        }
        // Claude Code gets the tools that hear of a process on its own.
        let counted = match to {
            AgentRuntime::ClaudeCli => CountedWork::Unmovable,
            AgentRuntime::Rho
            | AgentRuntime::Antigravity
            | AgentRuntime::Devin
            | AgentRuntime::Kiro => CountedWork::Results,
        };
        if runtime.has_background_work(counted) {
            return refused(
                "background work it started still runs or has a result it hasn't read; wait for it or stop it, then switch",
            );
        }
        let Some(folder) = StoredSession::agent_dir(stored) else {
            return refused("the session was saved before sessions had folders, so it has nowhere to keep the agent's files");
        };
        let started = StoredSession::started_by(stored)
            .map_err(|error| {
                Unswitchable::Failed(RpcError::new(
                    ErrorCode::InternalError,
                    format!("could not read who started the session: {error:#}"),
                ))
            })?
            .is_some();
        Ok(Switchable {
            stored: stored.clone(),
            folder,
            started,
        })
    }

    /// The agent that runs `session` on `to` (see [`bind_switched_agent`]),
    /// read from its file `stored`, as the reopen will bind it, and attended
    /// as `attended` says by what its starter hears. It is set to run
    /// `model`, never one its definition names, in `mode`, the session's, or
    /// the closest mode at least as strict that it takes, with that change
    /// of mode, if any. Refused with the modes it takes when none is that
    /// strict.
    async fn agent_for(
        &self,
        session: &LoadedSession,
        stored: StoredSession,
        mode: PermissionMode,
        (to, model): (AgentRuntime, &wire::ModelRef),
        attended: impl FnOnce(StarterHears) -> Attendance,
    ) -> Result<Successor, Unswitchable> {
        let (workspace, config, environment) = (
            session.workspace.clone(),
            (*session.config()).clone(),
            session.environment.clone(),
        );
        let (agent, is) = super::store::store_blocking("bind the agent", move || {
            bind_switched_agent(&workspace, &config, &stored, to, &environment)
        })
        .await
        .map_err(Unswitchable::Failed)?
        .map_err(Unswitchable::Refused)?;
        let hears = agent.agent().definition().starter_hears;
        let mut agent = agent.attended_as(attended(hears));
        let admitted = agent.permission_modes();
        let Some(settled) = mode.closest_at_least_as_strict(admitted.iter().copied()) else {
            return Err(Unswitchable::Failed(switch_refused(
                to,
                mode,
                &PermissionMode::strictest_first(admitted),
            )));
        };
        agent.set_permission_mode(settled).map_err(|error| {
            Unswitchable::Failed(RpcError::new(
                ErrorCode::InternalError,
                format!("could not set the agent's mode: {error:#}"),
            ))
        })?;
        agent.set_model(model.model.clone());
        Ok(Successor {
            agent,
            is,
            mode_change: (settled != mode)
                .then(|| PermissionModeChange::new(mode.into(), settled.into())),
        })
    }

    /// Reopens `session`, whose handoff node moved it to an agent, on that
    /// agent: it is unloaded, its Rho engine, which `engine` holds, torn
    /// down, and reopened with what it opened with, under `grant`, its
    /// job's. Its clients are detached as lagged, so they attach again to
    /// the reopened session, or as the daemon's stop told them if it began
    /// meanwhile. Answers with that session's options.
    async fn reopen_switched(
        &self,
        session: &Arc<LoadedSession>,
        mut engine: OwnedMutexGuard<Option<Engine>>,
        held: Held,
        grant: CallerContext,
    ) -> Result<wire::SessionOptions, RpcError> {
        let id = &session.id;
        // As the idle unload takes them, the stop first: the stop waits for
        // the first, and a request that would reopen the session for the
        // second, which the old engine's file must be let go under.
        let _unloading = tokio::select! {
            biased;
            () = self.stopping.cancelled() => return Err(stopping()),
            unloading = self.unloading.read() => unloading,
        };
        let _reopening = tokio::select! {
            biased;
            () = self.stopping.cancelled() => return Err(stopping()),
            reopening = self.reopening.lock(id) => reopening,
        };
        // From before it is unloaded.
        let open = self.begin_open();
        let _moving = self.moving.begin(&session.peer_wake.links);
        {
            let mut turn = session.turn();
            if !self.evict(&mut [(id, session, &mut *turn)]) {
                return Err(stopping());
            }
        }
        self.drain_uploads(session).await;
        let rho = engine.take();
        drop(engine);
        drop(held);
        if let Some(rho) = rho {
            #[cfg(unix)]
            self.hand_over_processes(id, &rho);
            rho.shutdown().await;
        }
        // To its clients it never closed.
        // The person who switches it is there.
        let with = OpenWith {
            watch: session.environment.watch().reopened(Presence::PersonThere),
            ..OpenWith::of_open(session, grant)
        };
        let reopened = self
            .reopen(&open, id, &with, FirstTurn::Daemon, /*within*/ None)
            .await;
        // Either way: a client attaching again finds the reopened session,
        // or reopens it itself and is told why it does not open. Evicted,
        // the session's feed is past the stop's reach, so it is told here.
        let told = self
            .stop_told
            .get()
            .copied()
            .unwrap_or(wire::DetachReason::Lagged);
        session.feed.close(told);
        Ok(reopened?.feed.options())
    }
}

/// The answer to a switch to `runtime` that did not happen, for `why`.
pub(super) fn could_not_switch(runtime: AgentRuntime, code: ErrorCode, why: &str) -> RpcError {
    let to = runtime.display_name();
    RpcError::new(code, format!("could not switch to {to}: {why}"))
}

/// The refusal of a switch to `runtime` of a session in `mode`, which takes
/// only `available`, strictest first, every one looser.
fn switch_refused(
    runtime: AgentRuntime,
    mode: PermissionMode,
    available: &[PermissionMode],
) -> RpcError {
    let message = format!(
        "could not switch to {}: it can't run {} or any stricter mode; it takes {}",
        runtime.display_name(),
        mode.label(),
        labels(available)
    );
    mode_unsupported(runtime, mode, available, message)
}
