//! A `model` change that moves a loaded Rho session to an agent of another
//! runtime in place: same id, file, job and clients (design §3.1). The
//! session's model hands the conversation off,
//! as for a model switch (`configure_handoff.rs`), into a handoff node whose
//! side moves the session's turns to the agent's runtime
//! (`session/engine_change.rs`); the daemon then reopens the session, which
//! now opens on that runtime, and its clients attach again to the reopened
//! one. The session keeps its agent there, with its instructions and tools,
//! or is refused; the runtime's own agent takes over only from rho's plain
//! one (`open_agent::bind_switched_agent`).
//!
//! A turn that only waits to send a request again makes way for the switch,
//! and goes on where that leaves the session (`make_way.rs`).
//!
//! Everything that refuses the switch is checked before anything changes.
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
    capabilities,
    engine::Engine,
    grant::OpenWith,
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

const WORK_NOT_DONE: &str =
    "wait for or stop the sessions, subagents and background work it started";
const WAITS_ON_WORD: &str =
    "it waits on notices, its questions, or word it owes its starter; let it finish first";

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

/// Why [`Sessions::switchable`] found the session cannot move.
enum Unswitchable {
    /// Something about the session refuses the switch, for people.
    Refused(String),
    /// Another refusal, or reading what decides it failed.
    Failed(RpcError),
}

impl Sessions {
    /// Moves `session`, whose engine `engine` holds and on which `held`
    /// counts this change, to the agent of the runtime that runs `model`,
    /// and answers with the reopened session's options. Refused, leaving
    /// the session as it was, when the runtime's program is not on the
    /// session's `PATH`, when the agent could not run it (see
    /// [`Self::switchable`]), or run it in a mode at least as strict as its
    /// own, or the session has no reply to hand off.
    pub(super) async fn switch_runtime(
        &self,
        session: &Arc<LoadedSession>,
        mut engine: OwnedMutexGuard<Option<Engine>>,
        held: Held,
        model: &wire::ModelRef,
    ) -> Result<wire::SessionOptions, RpcError> {
        let to = runtimes::model_runtime(model);
        let runtime = match engine.as_mut() {
            Some(Engine::Rho(runtime)) => runtime,
            // What the capability table refuses was refused before the
            // change queued; this backs it up.
            Some(Engine::Acp(_)) => {
                return Err(capabilities::rho_only(
                    session.runtime,
                    wire::SessionCapability::SwitchRuntime,
                ))
            }
            // Only the daemon's stop takes the runtime of a session in use.
            None => return Err(stopping()),
        };
        let could_not = |code: ErrorCode, why: &str| {
            RpcError::new(
                code,
                format!("could not switch to {}: {why}", to.display_name()),
            )
        };
        self.may_switch(session, to)
            .map_err(|why| could_not(ErrorCode::InvalidParams, &why))?;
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
        {
            // Under the turn lock every turn starts under. Only the daemon
            // starts one behind a queued switch (see `hold::Switch`): for a
            // result, or one a restart cut short, which runs first. From now
            // on none starts, so none is left behind when the session is
            // unloaded.
            let mut turn = session.turn();
            if matches!(self.jobs.session_job(&session.id), SessionJob::Busy(_)) {
                return Err(could_not(
                    ErrorCode::InvalidParams,
                    "a turn the daemon started on it runs first; send it again once it ends",
                ));
            }
            held.switch_under_way(&mut turn);
        }
        // The grant the reopen opens it under.
        let grant = self
            .jobs
            .grant_of(&session.job)
            .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "the session's job is gone"))?;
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
                |hears| acp_turns::attendance(StartedAs::of(started, hears), Opener::of(&grant)),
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
        super::store::store_blocking("ready the agent's folder", move || {
            settings::reset(&agents, &agent, unanswered.as_ref())
        })
        .await?;
        // The other runtimes run none of rho's agents, which it may start.
        let moves_children = to == AgentRuntime::ClaudeCli;
        if moves_children {
            self.move_choice_from_rho(&session.id, to, folder).await?;
        }
        super::handoff::run_change(session, runtime, planned, &config).await?;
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

    /// Why `session` can't move to an agent of runtime `to`, as far as it
    /// shows without the session's runtime, which a turn holds.
    pub(super) fn may_switch(
        &self,
        session: &LoadedSession,
        to: AgentRuntime,
    ) -> Result<(), String> {
        if session.bot.is_some() {
            // Its own tools would come with it.
            return Err("the session is the machine's bot's, which runs on rho alone".to_owned());
        }
        // As `rho/session/new` refuses an agent session, from the
        // environment the reopen opens it in.
        if let Some(why) = runtimes::unavailable(to, &session.environment.current()) {
            return Err(why);
        }
        if self.jobs.session_started_in_progress(&session.id) {
            return Err(WORK_NOT_DONE.to_owned());
        }
        if session.waits_on_others() {
            return Err(WAITS_ON_WORD.to_owned());
        }
        Ok(())
    }

    /// What `session`, which `runtime` runs, brings to a switch to the agent
    /// of runtime `to`, or why it cannot move: it is not saved in a
    /// folder of its own, it holds what that agent does not take, as an open
    /// on such an agent refuses, or it waits on what the agent could not
    /// take over: work it started that is not done, or word the idle
    /// unload would not drop either ([`LoadedSession::waits_on_word`]).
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
        if runtime.has_background_work(CountedWork::Results) {
            return refused(WORK_NOT_DONE);
        }
        if session.waits_on_word() {
            return refused(WAITS_ON_WORD);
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
