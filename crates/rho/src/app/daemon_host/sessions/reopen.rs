//! Reopening saved sessions on demand (#1661). A prompt or an attach for a
//! saved session the daemon has not loaded opens it from its file, in its
//! own workspace, and records its turns on the session's last session job,
//! or a new one when no daemon ran it, which goes with the session's unload
//! unless something used it. Cancel, steer, unsteer, answer, hold, and
//! configure never reopen one: a session that is not loaded has no turn to
//! act on, and a client attaches before it changes settings. A reopened
//! session runs with the settings it kept (see `open.rs`), and with the
//! directories and parts left out its file keeps, plus those of the
//! request that reopens it (see `setup.rs`).
//!
//! An observe never reopens a session: it reads one it finds unloaded and
//! leaves it so (see `observe.rs`).
//!
//! A session another process has open is refused as in use, and a workflow
//! node's session as its workflow's to continue. A finished subagent's
//! session reopens for a person's turns, held alone in this process so no
//! follow-up run of the subagent writes beside them; one whose run is under
//! way is refused as busy, or as in use when the run holds its file.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::{ErrorCode, RpcError};
use rho_sdk::SessionId;

use super::{
    grant::OpenWith,
    keyed_locks::{KeyGuard, KeyedLocks},
    open::{config_for_saved, open_session, Opening, OpensUnder},
    open_count::CountedOpen,
    open_failed,
    store::{store_blocking, store_failed},
    worktree::{Restore, Restored},
    writing, LoadedSession, SessionJobRecord, Sessions, TurnSlot,
};
use crate::{
    agent::AgentCatalog,
    app::{
        daemon_host::{
            jobs::{JobId, JobRecord, Keeping, SessionJob},
            wire::session_from_wire,
        },
        mesh::addressed::Addressed,
        session_runtime::kept_model,
    },
    caller_context::ModeCap,
    session::{
        InUseBy, SavedAgent, SavedRoot, Session as StoredSession, SessionEngine, SessionInUse,
        SessionOrigin,
    },
    workspace::{ProjectTrust, ProjectTrusts},
};

impl Sessions {
    /// The session `id` names, loaded: one the daemon has loaded, which
    /// leaves `with` and `first` unused, or a saved one it reopens with
    /// what `with` brings, its waiting results for `first` to take. Two
    /// requests for the same unloaded session open it once; different
    /// sessions open at the same time.
    pub(super) async fn session(
        &self,
        id: &rho_protocol::SessionId,
        with: &OpenWith,
        first: FirstTurn,
    ) -> Result<Arc<LoadedSession>, RpcError> {
        let id = parse_session(id)?;
        if let Some(session) = self.loaded().get(&id) {
            return Ok(Arc::clone(session));
        }
        let open = self.begin_open();
        let _reopening = self.reopening.lock(&id).await;
        // A request that held the lock first may have opened it.
        let loaded = self.loaded().get(&id).cloned();
        match loaded {
            Some(session) => Ok(session),
            None => self.reopen(&open, &id, with, first, /*within*/ None).await,
        }
    }

    /// Runs `use_session` on the session `id` names, loaded as
    /// [`Self::session`] loads it, under its turn lock and marked in use, so
    /// the idle unload cannot take it meanwhile (#1661). A session the
    /// unload took after the lookup is looked up again, which reopens it,
    /// or finds nothing saved for one it discarded: an unloaded session is
    /// never in `loaded`.
    /// A session it reopens for a prompt (`first`) waits for the prompt's
    /// turn to take its results, which a refused prompt gives back.
    pub(super) async fn enter_session<T>(
        &self,
        id: &rho_protocol::SessionId,
        with: &OpenWith,
        first: FirstTurn,
        use_session: impl FnOnce(&LoadedSession, &mut TurnSlot) -> Result<T, RpcError>,
    ) -> Result<(Arc<LoadedSession>, T), RpcError> {
        loop {
            let session = self.session(id, with, first).await?;
            let Some(mut turn) = session.enter() else {
                continue;
            };
            let used = use_session(&session, &mut turn);
            drop(turn);
            match (first, &used) {
                (FirstTurn::Prompt, Err(_)) => session.release_wake_for_prompt(),
                (FirstTurn::Prompt, Ok(_)) | (FirstTurn::Daemon, _) => {}
            }
            return used.map(|used| (session, used));
        }
    }

    /// The loaded session `id` names, or `None` for a saved session this
    /// daemon has not loaded. An id nothing is saved under is
    /// `SessionNotFound`.
    pub(super) async fn loaded_session(
        &self,
        id: &rho_protocol::SessionId,
    ) -> Result<Option<Arc<LoadedSession>>, RpcError> {
        let id = parse_session(id)?;
        if let Some(session) = self.loaded().get(&id) {
            return Ok(Some(Arc::clone(session)));
        }
        saved_workspace(&id).await.map(|_| None)
    }

    /// Reopens saved session `id` from its file, with what `with` brings,
    /// and records its turns on the session's last job, or a new one when
    /// no daemon has run it. One no client opens runs on its own model, in
    /// no more permissive a mode than `within` (see `unattended.rs`). The
    /// caller counts the open from before it waits for the session's reopen
    /// lock, or, if it unloads the session itself, from before that: an
    /// unloaded session is counted nowhere else.
    pub(super) async fn reopen(
        &self,
        _open: &CountedOpen<'_>,
        id: &SessionId,
        with: &OpenWith,
        first: FirstTurn,
        within: Option<ModeCap>,
    ) -> Result<Arc<LoadedSession>, RpcError> {
        // This request brings its own opening, so one an unload kept for
        // pull request news goes (see `pull_request_wake`).
        self.pull_requests.drop_opening(id);
        self.refuse_when_stopping()?;
        let mut last = match self.jobs.session_job(id) {
            SessionJob::Busy(job) => return Err(writing(&job, id)),
            SessionJob::Last(record) => Some(*record),
            SessionJob::New => None,
        };
        let global = config_for_saved(&self.settings).await?;
        if let Some(record) = &mut last {
            // Its job may outlive it, and a worktree is added back for a
            // session that is there only.
            saved_workspace(id).await?;
            let trust = with.hooks.decide(ProjectTrust::of_hooks_setting(&global));
            // Turns never get a checkout for reading.
            let _: Restored = self.restore_worktree(record, Restore::Turns, trust).await?;
        }
        let stored = saved_session(id, SavedFor::Turns).await?;
        self.refuse_half_back(stored.cwd())?;
        // Until it is loaded: its folder may be another session's worktree.
        let _opening = crate::worktree::opening(stored.cwd());
        let (record, recorded): (_, fn(JobRecord) -> SessionJobRecord) = match last {
            Some(record) => (record, SessionJobRecord::Reuse),
            None => (
                JobRecord {
                    keeping: Keeping::OnceUsed,
                    ..JobRecord::new_session(
                        JobId::generate(),
                        stored.cwd().to_path_buf(),
                        id.clone(),
                    )
                },
                SessionJobRecord::Register,
            ),
        };
        // The session opens under the grant `with` brings, held to its
        // job's depth and limit, whatever its last turn ran under, so its
        // record never says another than its environment carries. A session
        // no job of the daemon wrote yet has none, so it sits at depth 0.
        // Work of the bot keeps the grant it was given: a client that only
        // opens it takes nothing over.
        let mut asked = with.grant.clone();
        if self
            .bots
            .all()
            .iter()
            .any(|bot| bot.has_work_of(id.as_str()))
        {
            asked = asked.narrowed_to(&record.grant.scope);
        }
        let with = &with.granted(record.held(asked));
        let record = recorded(JobRecord {
            grant: with.grant.clone(),
            ..record
        });
        let job = record.job().id.clone();
        let hold = match within {
            Some(cap) => Some((kept_model(&stored).map_err(open_failed)?, cap)),
            None => None,
        };
        let opened = open_session(
            Opening::Saved(stored),
            with,
            &self.subagents,
            self.run_services(),
            &self.settings,
            global,
            OpensUnder {
                job: &job,
                remote_starter: self
                    .jobs
                    .parent_address_of(&job)
                    .and_then(Addressed::into_remote),
            },
        )
        .await?;
        // Before it is added, which may start a turn.
        let opened = match hold {
            Some((own_model, cap)) => opened.held_to(own_model.as_ref(), cap).await?,
            None => opened,
        };
        let session = self.add(record, opened, first).await?;
        tracing::info!(session = %id, %job, "reopened session");
        Ok(session)
    }
}

/// Which turn takes the results a session waits on first, when a request
/// opens it, as the notices its load tells it of the sessions it started,
/// after a restart (see `Sessions::tell_untold_ends`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FirstTurn {
    /// One the daemon starts to deliver them, as it does once the session
    /// loads.
    Daemon,
    /// The opening prompt's, at its first boundary: the daemon starts none
    /// for them meanwhile, which would find the session busy as the prompt
    /// starts its turn (see `LoadedSession::hold_wake_for_prompt`).
    Prompt,
}

/// One lock per saved session being reopened, so concurrent requests for a
/// session reopen it once while different sessions reopen at the same time.
/// The idle unload holds a session's through its teardown, so a reopen does
/// not find the file still held by the old runtime.
pub(super) type ReopenLocks = KeyedLocks<SessionId>;

/// A held [`ReopenLocks`] lock.
pub(super) type ReopenGuard<'a> = KeyGuard<'a, SessionId>;

/// The workspace of the session saved under `id`; `SessionNotFound` when
/// nothing is.
pub(super) async fn saved_workspace(id: &SessionId) -> Result<PathBuf, RpcError> {
    let found = {
        let id = id.clone();
        store_blocking(LOOK_UP, move || StoredSession::workspace_of(id.as_str())).await?
    };
    found.ok_or_else(|| not_found(id))
}

/// The file of the session saved under `id` in `rho_home`; `SessionNotFound`
/// when nothing is.
pub(super) async fn saved_file(rho_home: &Path, id: &SessionId) -> Result<PathBuf, RpcError> {
    let found = {
        let (rho_home, id) = (rho_home.to_path_buf(), id.clone());
        store_blocking(LOOK_UP, move || {
            StoredSession::file_of(&rho_home, id.as_str())
        })
        .await?
    };
    found.ok_or_else(|| not_found(id))
}

/// What a saved session is opened for, besides reading it
/// ([`saved_to_read`]), which any session allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SavedFor {
    /// A client's turns, which a workflow node's session refuses: only its
    /// workflow continues it, and a client's turns there would interleave
    /// with the workflow's when it resumes the node. A subagent's session
    /// takes them while no run of the subagent writes it.
    Turns,
    /// Forking it, which a workflow node's session refuses as for turns,
    /// and `fork.rs` refuses for other sessions it cannot run.
    Fork,
}

/// The session saved under `id`, opened in its own workspace for `purpose`.
pub(super) async fn saved_session(
    id: &SessionId,
    purpose: SavedFor,
) -> Result<StoredSession, RpcError> {
    let cwd = saved_workspace(id).await?;
    let id = id.clone();
    tokio::task::spawn_blocking(move || open_saved(&cwd, &id, purpose))
        .await
        .map_err(|error| store_failed(LOOK_UP, &error.into()))?
}

/// The session saved under `id`, opened in its own workspace to read what
/// it saved, as an observe does, a child session's too.
pub(super) async fn saved_to_read(id: &SessionId) -> Result<StoredSession, RpcError> {
    let cwd = saved_workspace(id).await?;
    let id = id.clone();
    tokio::task::spawn_blocking(move || open_exact(&cwd, &id).map_err(RpcError::from))
        .await
        .map_err(|error| store_failed(LOOK_UP, &error.into()))?
}

/// What a failed lookup of a saved session could not do.
const LOOK_UP: &str = "look the session up";

/// Why [`open_exact`] could not open a session.
enum NotOpened {
    /// Something else holds it.
    InUse(SessionInUse),
    Refused(RpcError),
}

impl From<NotOpened> for RpcError {
    fn from(not_opened: NotOpened) -> Self {
        match not_opened {
            NotOpened::InUse(in_use) => in_use_error(&in_use),
            NotOpened::Refused(error) => error,
        }
    }
}

/// Opens the session saved under `id` in `cwd`'s workspace, unless another
/// process has it open, or this one alone. Blocking.
fn open_exact(cwd: &Path, id: &SessionId) -> Result<StoredSession, NotOpened> {
    match StoredSession::open_exact_in_workspace(cwd, id.as_str()) {
        Ok(Some((stored, _history))) => Ok(stored),
        // Deleted since the index named it.
        Ok(None) => Err(NotOpened::Refused(not_found(id))),
        Err(error) => match error.downcast::<SessionInUse>() {
            Ok(in_use) => Err(NotOpened::InUse(in_use)),
            Err(error) => Err(NotOpened::Refused(open_failed(error))),
        },
    }
}

/// [`open_exact`], for `purpose`, unless `purpose` refuses it (see
/// [`SavedFor`]). Blocking.
fn open_saved(cwd: &Path, id: &SessionId, purpose: SavedFor) -> Result<StoredSession, RpcError> {
    // An external agent run's holds what the run showed, not a conversation
    // Rho can continue, and an engine this Rho does not know runs nothing
    // here: both refused from the header, before opening the file takes its
    // lease. One whose header does not read fails to open below.
    if purpose == SavedFor::Turns {
        match StoredSession::engine_by_id(cwd, id.as_str()) {
            Ok(Some(SessionEngine::Acp { .. })) => {
                return Err(RpcError::new(
                    ErrorCode::SessionOpenFailed,
                    format!(
                        "session {id} is a run on another agent runtime's, which Rho cannot continue; observe it instead"
                    ),
                ));
            }
            Ok(Some(SessionEngine::Unknown)) => {
                return Err(unknown_engine(id));
            }
            Ok(
                None | Some(SessionEngine::AcpSession { .. } | SessionEngine::AgentSession { .. }),
            )
            | Err(_) => {}
        }
    }
    let stored = open_exact(cwd, id).map_err(|not_opened| match (purpose, not_opened) {
        // Only a subagent's session is held alone (below), which no fork
        // takes, so the fork is refused as for good, not as for now.
        (SavedFor::Fork, NotOpened::InUse(in_use)) if in_use.by() == InUseBy::OpenAloneHere => {
            super::fork::unforkable(id.as_str(), super::fork::SUBAGENTS)
        }
        (_, not_opened) => not_opened.into(),
    })?;
    let origin = stored.origin().map_err(open_failed)?;
    match (origin, purpose) {
        (Some(SessionOrigin::WorkflowNode), SavedFor::Turns | SavedFor::Fork) => {
            return Err(RpcError::new(
                ErrorCode::SessionOpenFailed,
                format!(
                    "session {id} is a workflow node's; only the workflow that ran it continues it"
                ),
            ));
        }
        (_, SavedFor::Fork) => super::fork::refuse_unforkable(&stored, origin)?,
        (Some(SessionOrigin::Subagent), SavedFor::Turns) => {
            // A follow-up of the subagent opens the file in this process,
            // which would share its lock and write beside these turns. A run
            // of it under way already holds it, so this is refused.
            stored
                .hold_alone()
                .map_err(|in_use| in_use_error(&in_use))?;
        }
        (
            Some(
                SessionOrigin::Interactive
                | SessionOrigin::Acp
                | SessionOrigin::Daemon
                | SessionOrigin::Run
                | SessionOrigin::Fork
                | SessionOrigin::Unknown,
            )
            | None,
            SavedFor::Turns,
        ) => {}
    }
    Ok(stored)
}

/// The refusal of session `id`, which an agent runtime ran that this rho
/// does not know, or whose record is gone.
pub(super) fn unknown_engine(id: &SessionId) -> RpcError {
    RpcError::new(
        ErrorCode::SessionOpenFailed,
        format!("session {id} ran on an agent runtime this daemon cannot name"),
    )
}

fn in_use_error(in_use: &SessionInUse) -> RpcError {
    RpcError::new(ErrorCode::SessionInUse, in_use.to_string())
}

pub(super) fn parse_session(id: &rho_protocol::SessionId) -> Result<SessionId, RpcError> {
    session_from_wire(id).map_err(|_| RpcError::new(ErrorCode::InvalidParams, "not a session id"))
}

pub(super) fn not_found(id: &SessionId) -> RpcError {
    RpcError::new(
        ErrorCode::SessionNotFound,
        format!("no session is saved under {id}"),
    )
}

/// The project trust `stored` is read under, which no client is there to
/// grant: none when the agents it was saved as are found without, so a
/// project file never stands in for an agent saved without trust; else the
/// project's agents and plugins, which a session saved as one of them
/// needs. A read only parses them: it starts no hooks, tool sources, or
/// turns.
pub(super) fn reading_trust(stored: &StoredSession) -> anyhow::Result<ProjectTrusts> {
    let catalog = AgentCatalog::discover(stored.cwd(), ProjectTrusts::UNTRUSTED)?;
    let found = |saved: &SavedAgent| catalog.find(&saved.id).is_ok();
    let (root, delegated) = (stored.root_agent()?, stored.delegated_agent()?);
    let root = root.as_ref().map(SavedRoot::agent);
    let found_untrusted = root.into_iter().chain(delegated.iter()).all(found);
    Ok(if found_untrusted {
        ProjectTrusts::UNTRUSTED
    } else {
        ProjectTrusts {
            agents: ProjectTrust::Trusted,
            plugins: ProjectTrust::Trusted,
            ..ProjectTrusts::UNTRUSTED
        }
    })
}
