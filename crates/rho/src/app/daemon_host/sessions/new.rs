//! Opening a new session for `rho/session/new`, in its workspace or in a
//! worktree added for it, and registering the job of its turns.
//!
//! A session opened under a `parent` takes what a person chose for the
//! sessions its choosing session starts (see `configure.rs`): its runtime,
//! unless the `new` names its own runtime, agent or model, and its
//! permission mode and model, before anything else can reach it, kept as
//! its own settings, and a copy of the choice itself, kept as its own, in
//! its folder on another runtime than rho's, so the sessions it starts take
//! it too. The choosing session is the nearest session a person or session
//! control opened: the parent itself, or, for a subagent's or workflow
//! node's session, the session whose turn runs that, found as the grant of
//! a session it starts is, through the job writing it or, once that run
//! ended, the latest run that wrote it. A parent this daemon has no job
//! record of, such as a subagent whose job was never recorded or one an
//! in-process rho runs, is found through its file instead: a subagent's
//! session records the session that started it, with that session's
//! workspace, followed up to the first session that is no subagent's. Its
//! choice is read before the session opens, for the runtime and model it
//! opens on, before adding a worktree for an external runtime to check
//! the inherited mode, and again just before it applies: from its feed while it is
//! loaded, as it is while its turn runs, else from its file, or its folder
//! for a session an agent runs. A runtime the choice decided that changed
//! between reads fails the `new` rather than run the session on one
//! nobody chose now. A choice that cannot be read or taken, or a recorded
//! owner whose file cannot be read, fails the `new` rather than open the
//! session on the config's, which may be looser.
//!
//! One gap remains, reached only when this daemon has no job record of the
//! parent: a parent whose file records no owner to follow, a workflow
//! node's session or a subagent of a session that had saved nothing yet,
//! is its own choosing session, and chose nothing, so the session takes
//! the config's. So does a session started without a parent, or under one
//! nothing is saved under, as any new session does.

use std::{future::Future, path::Path, pin::Pin};

use anyhow::Context as _;
use rho_protocol::{
    self as wire, ErrorCode, RpcError, SessionNewParams, SessionNewQuery, SessionNewResponse,
};
use rho_sdk::SessionId;

use super::{
    acp_turns,
    configure::{
        parse_permission_mode, set_up_new_session, set_up_started_agent_session, NewModel,
    },
    engine::Engine,
    grant, mode_cap,
    open::{bind_external, config_for_new, open_session, OpenWith, Opening, OpensOn, OpensUnder},
    open_failed::{open_failed, ModeUnsupported},
    options, reopen,
    reopen::FirstTurn,
    started_agent::{OwnModel, StartRequest},
    store::store_blocking,
    worktree, Admission, JobId, JobRecord, Keeping, SessionJob, SessionJobRecord, Sessions,
};
use crate::{
    agent::{AgentRuntime, SessionAge},
    app::{
        agent_binding::{root_host_tools, AgentBinder, ExternalAgent, LaunchTools},
        daemon_host::{runtimes, wire::session_to_wire},
        mesh::addressed::Addressed,
    },
    permission::PermissionMode,
    session::{Session as StoredSession, SessionTarget},
    session_environment::SessionEnvironment,
};

/// The agent a new session runs as and what runs it, given the `runtime`
/// and `agent` its client named. On rho's loop the agent may not be another
/// runtime's session agent; on another runtime it is that runtime's own
/// unless `agent` names one, which the bind refuses where the runtime can't
/// run it (`agent::on_runtime`). With no `runtime`, another runtime's
/// session agent runs on its own, any other on rho's loop.
fn runtime_agent(
    runtime: Option<wire::AgentRuntime>,
    agent: Option<String>,
) -> Result<(Option<String>, AgentRuntime), RpcError> {
    let invalid = |message: String| RpcError::new(ErrorCode::InvalidParams, message);
    let named = agent
        .as_deref()
        .and_then(crate::agent::session_agent_runtime);
    let Some(runtime) = runtime else {
        return Ok((agent, named.unwrap_or(AgentRuntime::Rho)));
    };
    let runtime = AgentRuntime::try_from(runtime).map_err(|_| {
        invalid("the session's runtime is one this daemon does not know".to_owned())
    })?;
    match (runtime.session_agent(), agent, named) {
        (None, Some(agent), Some(named)) => Err(invalid(format!(
            "agent '{agent}' runs only sessions on {named}"
        ))),
        (None, agent, _) => Ok((agent, runtime)),
        (Some(session_agent), agent, _) => Ok((agent.or(Some(session_agent.to_owned())), runtime)),
    }
}

/// The agent a session in a worktree of `workspace` is to run as on
/// `runtime`, an external one, bound to check the session before the
/// worktree is added. One of rho's own agents is found in `workspace`'s
/// catalog, as the worktree's is not there yet to read.
async fn worktree_external(
    agent: Option<&str>,
    runtime: AgentRuntime,
    workspace: &Path,
    global: &crate::config::Config,
    with: &OpenWith,
) -> anyhow::Result<ExternalAgent> {
    let id = match agent {
        Some(agent) if runtime.session_agent() != Some(agent) => agent.to_owned(),
        _ => return worktree_agent(runtime, global, with),
    };
    let (workspace, config) = (workspace.to_path_buf(), global.clone());
    let environment = SessionEnvironment::new(with.environment.clone());
    crate::credential_store::read_off_workers(move || {
        bind_external(&workspace, &config, &id, runtime, &environment)
    })
    .await?
}

/// Bind only the embedded session agent. Even an untrusted catalog lookup
/// reads plugin manifests from a checkout the session won't run in.
fn worktree_agent(
    runtime: AgentRuntime,
    config: &crate::config::Config,
    with: &OpenWith,
) -> anyhow::Result<ExternalAgent> {
    let definition = runtime
        .session_agent()
        .and_then(crate::agent::builtin_definition)
        .context("missing built-in session agent")?;
    AgentBinder::bind_session(
        definition.into(),
        (runtime, SessionAge::New),
        root_host_tools(config, LaunchTools::All),
        config,
        with.environment.credentials().as_ref(),
    )?
    .into_external()
    .map_err(|_| anyhow::anyhow!("{runtime}'s session agent runs on rho's own loop"))
}

pub(super) const UNREADABLE_CHOICE: &str =
    "this rho could not read the saved choice, as when a newer rho saved it";

pub(super) fn choice_refused(choosing: &SessionId, part: &str, message: &str) -> RpcError {
    RpcError::new(
        ErrorCode::SessionOpenFailed,
        format!("could not open the session {part} chosen for the sessions {choosing} starts: {message}"),
    )
}

/// An explicit opening mode replaces the starter's mode, not its saved choice.
pub(super) fn apply_started_mode(
    choosing: &SessionId,
    mode: Option<PermissionMode>,
    asked: Option<PermissionMode>,
    apply: impl FnOnce(PermissionMode) -> anyhow::Result<()>,
) -> Result<(), RpcError> {
    if let (Some(mode), None) = (mode, asked) {
        apply(mode).map_err(|error| {
            choice_refused(choosing, "in the permission mode", &format!("{error:#}"))
        })?;
    }
    Ok(())
}

/// What decides a new session's runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuntimeFrom {
    /// Its `new`: the runtime, agent, or model of rho's it names, or, with
    /// no choice that applies, rho's loop.
    Request,
    /// The choice of its choosing session: another runtime, or `None` for
    /// rho's loop.
    Choice(Option<wire::AgentRuntime>),
}

impl RuntimeFrom {
    /// A changed choice only invalidates a runtime picked by that choice.
    fn check_choice(
        self,
        choosing: &SessionId,
        now: Option<wire::AgentRuntime>,
    ) -> Result<(), RpcError> {
        match self {
            Self::Choice(decided) if now != decided => Err(RpcError::new(
                ErrorCode::SessionOpenFailed,
                format!(
                    "could not open the session: the runtime chosen for the sessions {choosing} starts changed while it opened; start it again"
                ),
            )),
            Self::Request | Self::Choice(_) => Ok(()),
        }
    }
}

/// The session whose choice applies to the sessions a parent starts, as
/// [`Sessions::choosing_session`] finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Choosing {
    id: SessionId,
    /// The workspace its file is in, when the walk of saved files found it
    /// there, so its choice is read there and not from another workspace's
    /// session of the same id. `None` for one found through this daemon's
    /// jobs, or one nothing is saved under, whose file is found by id.
    saved_in: Option<std::path::PathBuf>,
}

/// Who opens a new session here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum Opener {
    /// A client of this daemon. A `started_by` or `started_by_machine` it
    /// sends is ignored: only a linked machine names what started it.
    Client,
    /// A linked machine, naming what on it starts the session.
    LinkedMachine(RemoteStarter),
}

impl Opener {
    /// How the turns of a session it opens get under way, `parented` when
    /// it names a parent here. Every session a linked machine opens shares
    /// the agent budget, as one a session here started does: a linked
    /// machine reaches no further past that budget than its agents here
    /// would.
    fn admission(&self, parented: bool) -> Admission {
        match self {
            Self::LinkedMachine(_) => Admission::SharedBudget,
            // A session started from one no daemon job writes still shares
            // the budget, with no parent to show.
            Self::Client if parented => Admission::SharedBudget,
            Self::Client => Admission::Immediate,
        }
    }
}

/// The permission mode a new session's `rho/session/new` asks for, and
/// how it gets it.
#[derive(Clone, Copy, Debug)]
enum AskedMode {
    /// None: it opens in the mode its config or its starter's choice gives
    /// it.
    Unasked,
    /// It opens in this one, as its client may change its mode.
    OpensIn(crate::permission::PermissionMode),
    /// It opens as unasked, then is put in this one, which may be no more
    /// permissive than that ([`Sessions::hold_to_asked`]), as a linked
    /// machine changes no session's mode.
    HeldTo(crate::permission::PermissionMode),
}

/// What on a linked machine starts a session it opens here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum RemoteStarter {
    /// A session of it, whose call starts this one: its job records it as
    /// its [`JobRecord::parent_address`].
    Session(Addressed),
    /// The machine itself, with no session in the call, as an outside
    /// agent's there: its job records it as its
    /// [`JobRecord::started_by_machine`].
    Machine(wire::MachineStarter),
    /// The machine, naming no starter, as no rho sends: its job records
    /// none.
    Unnamed,
}

impl Sessions {
    /// Checks the mode `agent`, bound by [`worktree_external`], opens in
    /// before a worktree is added. The actual open still binds in the
    /// checkout and reads the starter's choice again before setup.
    async fn check_worktree_modes(
        &self,
        agent: ExternalAgent,
        with: &OpenWith,
        started: bool,
        opens_in: Option<PermissionMode>,
        choice: Option<(&Choosing, RuntimeFrom)>,
    ) -> Result<(), RpcError> {
        let attendance = acp_turns::attendance(started, acp_turns::Opener::of(&with.grant));
        let agent = agent.attended_as(attendance);
        let inherited = match choice {
            Some((choosing, from)) => {
                let now = self.chosen_by(choosing).await?;
                from.check_choice(&choosing.id, now.runtime)?;
                Some((&choosing.id, now.permission_mode))
            }
            None => None,
        };
        let mode = opens_in.unwrap_or(agent.permission_mode());
        agent
            .admits(mode)
            .map_err(|error| open_failed(ModeUnsupported::of(&agent, mode, &error).into()))?;
        if let Some((choosing, mode)) = inherited {
            let mode = mode
                .map(PermissionMode::try_from)
                .transpose()
                .map_err(|_| {
                    choice_refused(choosing, "in the permission mode", UNREADABLE_CHOICE)
                })?;
            apply_started_mode(choosing, mode, opens_in, |mode| agent.admits(mode))?;
        }
        Ok(())
    }

    /// Opens a new session in `cwd`, or in a worktree added for it, as
    /// `agent` on `runtime`, with the client's `setup`, and registers the
    /// job of its turns, for a client of this daemon.
    ///
    /// Returns a boxed future rather than being an `async fn`: in a debug
    /// build, each caller would otherwise keep room for the whole open on
    /// the stack under it, which overflowed the daemon's worker stack.
    pub(in crate::app::daemon_host) fn open_new(
        &self,
        query: SessionNewQuery,
    ) -> Pin<Box<dyn Future<Output = Result<SessionNewResponse, RpcError>> + Send + '_>> {
        Box::pin(self.open_new_for(query, Opener::Client))
    }

    /// [`Self::open_new`], for `opener`. A session that opens under a
    /// grant's mode cap is held to it ([`Self::hold_to_cap`]).
    pub(in crate::app::daemon_host) async fn open_new_for(
        &self,
        query: SessionNewQuery,
        opener: Opener,
    ) -> Result<SessionNewResponse, RpcError> {
        let (started_by, started_by_machine) = match &opener {
            Opener::LinkedMachine(RemoteStarter::Session(session)) => (Some(session.clone()), None),
            Opener::LinkedMachine(RemoteStarter::Machine(machine)) => (None, Some(machine.clone())),
            Opener::LinkedMachine(RemoteStarter::Unnamed) | Opener::Client => (None, None),
        };
        let SessionNewQuery {
            params:
                SessionNewParams {
                    cwd,
                    environment,
                    agent,
                    setup,
                    parent,
                    grant,
                    worktree,
                },
            runtime,
            runtime_options,
            permission_mode,
            ..
        } = query;
        let runtime_options = crate::runtime_options::RuntimeOptions::from(runtime_options);
        let permission_mode = permission_mode.map(parse_permission_mode).transpose()?;
        let asked = match (permission_mode, &opener) {
            (None, _) => AskedMode::Unasked,
            (Some(mode), Opener::Client) => AskedMode::OpensIn(mode),
            (Some(mode), Opener::LinkedMachine(_)) => AskedMode::HeldTo(mode),
        };
        let opens_in = match asked {
            AskedMode::OpensIn(mode) => Some(mode),
            AskedMode::Unasked | AskedMode::HeldTo(_) => None,
        };
        self.refuse_when_stopping()?;
        let (workspace, opening_in) = self.workspace_to_open(&cwd)?;
        // Before the open resolves them, so one gone already fails it.
        self.keep_added_dirs(&setup.additional_directories);
        // Resolved before the session opens, so a malformed parent, or
        // one whose choosing session is lost, opens nothing.
        let parent = parent.as_ref().map(reopen::parse_session).transpose()?;
        let parent_job = parent.as_ref().and_then(|parent| self.job_writing(parent));
        let choosing = match &parent {
            Some(parent) => Some(self.choosing_session(parent, parent_job.as_ref()).await?),
            None => None,
        };
        // Read for the runtime and model the session opens on; what it
        // takes once it opened is read again (below).
        let chosen = match &choosing {
            Some(choosing) => Some(self.chosen_by(choosing).await?),
            None => None,
        };
        let names_runtime = runtime.is_some() || agent.is_some() || setup.model.is_some();
        let runtime_from = match &chosen {
            Some(chosen) if !names_runtime => RuntimeFrom::Choice(chosen.runtime),
            _ => RuntimeFrom::Request,
        };
        let chosen_runtime = match runtime_from {
            RuntimeFrom::Choice(runtime) => runtime,
            RuntimeFrom::Request => None,
        };
        let (agent, engine) = runtime_agent(runtime.or(chosen_runtime), agent)?;
        // The session job whose turn runs the parent: the parent's own, or,
        // when a subagent run or workflow node writes the parent, that of
        // the session that started it. The new session opens with no more
        // than that turn could give, and its file records that session as
        // the one that started it, which a client can list, as it cannot a
        // run's own session. A parent no job of this daemon writes records
        // none.
        let starter = parent_job
            .as_ref()
            .and_then(|job| self.jobs.runs_under(job));
        let opening = grant::opening(
            grant::asked(grant, &environment)?,
            starter.as_ref().map(|starter| &starter.grant),
        );
        let with = OpenWith::under(opening, &environment, setup)?;
        // Checked before anything opens, against the cap the session opens
        // under, as a prompt of a session running above it is refused; its
        // runtime checks it as the session opens (below), as it checks a
        // mode change.
        if let (Some(mode), Some(cap)) = (permission_mode, with.grant.scope.max_mode) {
            mode_cap::refuse_asked(mode, cap)?;
        }
        // Refused now, as `rho/runtime/list` tells the client it would be,
        // whether `runtime` or `agent` chose the runtime, rather than by
        // the session's first turn, which may wait for a slot first; and
        // before a worktree is added for it. A runtime the starting session
        // chose fails the same way, naming the choice, rather than open the
        // session on rho's loop.
        if let Some(reason) = runtimes::unavailable(engine, &with.environment) {
            let message = match (chosen_runtime, &choosing) {
                (Some(_), Some(choosing)) => format!(
                    "could not open the session on {} chosen for the sessions {} starts: {reason}",
                    engine.display_name(),
                    choosing.id
                ),
                _ => format!("could not open session: {reason}"),
            };
            return Err(RpcError::new(ErrorCode::SessionOpenFailed, message));
        }
        runtimes::check_runtime_options(engine, &runtime_options)
            .map_err(|error| RpcError::new(ErrorCode::InvalidParams, error))?;
        // What the agent it names takes from its starter, for a session
        // another starts on rho's loop, refused when its starter's choice of
        // runtime may not run it: read before a worktree is added, so a
        // refusal adds none.
        let own_model = match (&runtime, &with.setup.model) {
            (_, Some(_)) => OwnModel::Named,
            (Some(_), None) => OwnModel::OnNamedRuntime,
            (None, None) => OwnModel::Undecided,
        };
        let started_agent = match (engine, &choosing) {
            (AgentRuntime::Rho, Some(choosing)) => {
                let request = StartRequest {
                    workspace: workspace.path(),
                    agent: agent.as_deref(),
                    trust: with.environment.project_trusts(),
                    choosing: &choosing.id,
                    own_model,
                };
                let chosen_runtime = chosen.as_ref().and_then(|chosen| chosen.runtime);
                self.started_agent(request, chosen_runtime).await?
            }
            _ => None,
        };
        let global = config_for_new(&self.settings).await?;
        // Added last, once the request is otherwise sound, since a failed
        // open leaves it behind.
        let (workspace, worktree) = match worktree {
            false => (workspace, None),
            true => {
                if engine != AgentRuntime::Rho {
                    let agent = agent.as_deref();
                    let bound = worktree_external(agent, engine, workspace.path(), &global, &with)
                        .await
                        .map_err(open_failed)?;
                    self.check_worktree_modes(
                        bound,
                        &with,
                        starter.is_some(),
                        opens_in,
                        choosing.as_ref().map(|choosing| (choosing, runtime_from)),
                    )
                    .await?;
                }
                let start = crate::worktree::Start::of(&global);
                let (workspace, added) =
                    worktree::add_for_session(&self.worktrees, &workspace, start).await?;
                (workspace, Some(added))
            }
        };
        // The model its starter runs on, for an agent that opens on it.
        let starters = started_agent
            .as_ref()
            .and_then(|started| started.starters.clone());
        // A model the client names, else its starter's for an agent that
        // opens on it, else the one the starting session chose for rho's
        // loop, which the session switches to once it opens all the same
        // (below). An agent on another runtime takes its chosen model once
        // it opened.
        let opens_on = match (engine, &with.setup.model, starters, chosen) {
            (AgentRuntime::Rho, Some(asked), ..) => Some(OpensOn::Asked(asked.clone())),
            (AgentRuntime::Rho, None, Some(starters), _) => Some(OpensOn::Starters(starters)),
            (AgentRuntime::Rho, None, None, Some(chosen)) if chosen.runtime.is_none() => {
                chosen.model.map(OpensOn::Chosen)
            }
            _ => None,
        };
        let new_model = match (&with.setup.model, &opens_on) {
            (Some(asked), _) => NewModel::Asked(asked),
            (None, Some(OpensOn::Starters(_))) => NewModel::Starters,
            (None, Some(OpensOn::Asked(_) | OpensOn::Chosen(_)) | None) => NewModel::Chosen,
        };
        // Named again once it opened, should the choice refuse it then.
        let opened_agent = agent.clone();
        let job = JobId::generate();
        let mut opened = open_session(
            Opening::New {
                workspace,
                agent,
                runtime: engine,
                started_by: starter.map(|starter| starter.session),
                model: opens_on,
                permission_mode: opens_in,
            },
            &with,
            &self.subagents,
            self.run_services(),
            &self.settings,
            global,
            OpensUnder {
                job: &job,
                remote_starter: started_by.clone().and_then(Addressed::into_remote),
            },
        )
        .await
        .map_err(|error| worktree::kept(error, worktree.as_ref()))?;
        // Read now, so a change a person made while the session opened
        // counts, and applied before it is added, so no prompt finds it on
        // the config's.
        let started = match &choosing {
            Some(choosing) => self
                .chosen_by(choosing)
                .await
                .map(|chosen| Some((&choosing.id, chosen))),
            None => Ok(None),
        };
        // A runtime the choice decided that changed meanwhile fails the
        // open rather than run the session on one nobody chose now; so does
        // a choice of another runtime made meanwhile for an agent that runs
        // only on rho's loop.
        let started = match (&started_agent, started) {
            (Some(started_agent), Ok(Some((choosing, now)))) => started_agent
                .refused_under(opened_agent.as_deref(), choosing, now.runtime)
                .map(|()| Some((choosing, now))),
            (_, started) => started,
        };
        let started = started.and_then(|started| {
            if let Some((choosing, now)) = &started {
                runtime_from.check_choice(choosing, now.runtime)?;
            }
            Ok(started)
        });
        let set_up = match (started, &mut opened.engine) {
            (Err(error), _) => Err(error),
            (Ok(started), Engine::Rho(runtime)) => {
                set_up_new_session(runtime, &opened.config, started, new_model, opens_in).await
            }
            (Ok(Some((choosing, chosen))), Engine::Acp(turns)) => {
                set_up_started_agent_session(turns, engine, choosing, chosen, opens_in)
                    .and_then(|()| open_with(turns, runtime_options, opens_in))
            }
            (Ok(None), Engine::Acp(turns)) => open_with(turns, runtime_options, opens_in),
        };
        if let Err(error) = set_up {
            // Never added, so nothing else holds the runtime.
            opened.engine.discard_new().await;
            return Err(worktree::kept(error, worktree.as_ref()));
        }
        let session = opened.engine.session_id().clone();
        let cap = with.grant.scope.max_mode;
        let record = JobRecord {
            admission: opener.admission(/*parented*/ parent.is_some()),
            parent: parent_job,
            parent_address: started_by,
            started_by_machine,
            keeping: match opened.engine.persistence() {
                crate::session::SessionPersistence::Saved => Keeping::Stored,
                crate::session::SessionPersistence::Ephemeral => Keeping::MemoryOnly,
            },
            // A session that opens under a limit keeps it: no later
            // prompt widens it (#1796).
            grant_limit: (!with.grant.is_root()).then(|| with.grant.clone()),
            grant: with.grant,
            worktree: worktree.clone(),
            ..JobRecord::new_session(
                job.clone(),
                opened.engine.workspace_root().to_path_buf(),
                session.clone(),
            )
        };
        let added = self
            .add(
                SessionJobRecord::Register(record),
                opened,
                FirstTurn::Daemon,
            )
            .await
            .map_err(|error| worktree::kept(error, worktree.as_ref()))?;
        // The session's job names its workspace now.
        drop(opening_in);
        tracing::info!(%session, %job, "opened session");
        let mut opened = SessionNewResponse {
            session: session_to_wire(session),
            options: added.feed.options(),
            worktree,
        };
        match (asked, cap) {
            // Within the cap already, and a mode no more permissive than
            // the session opened in, so within it too.
            (AskedMode::HeldTo(mode), _) => self.hold_to_asked(&mut opened, mode).await?,
            (AskedMode::Unasked | AskedMode::OpensIn(_), Some(cap)) => {
                self.hold_to_cap(&mut opened, cap).await?;
            }
            (AskedMode::Unasked | AskedMode::OpensIn(_), None) => {}
        }
        Ok(opened)
    }

    /// The job writing `session`, a new session's parent (#1714): the one
    /// under way, as the turn of a session that starts another is, else the
    /// latest job of its turns. `None` for a session no job of this daemon
    /// writes, such as one an in-process rho runs.
    fn job_writing(&self, session: &SessionId) -> Option<JobId> {
        match self.jobs.session_job(session) {
            SessionJob::Busy(job) => Some(job),
            SessionJob::Last(record) => Some(record.id),
            SessionJob::New => None,
        }
    }

    /// The session whose choice applies to a session `parent` starts, when
    /// `writer` is the job writing `parent`: the nearest session job's at
    /// or above `writer`, as a session `parent` starts takes that one's
    /// grant, so a subagent or workflow node of a session starts sessions
    /// under that session's choice. When no job of this daemon writes
    /// `parent`, the same of the latest run that wrote it and has ended
    /// (`JobRegistry::last_run_writing`); when no job of this daemon ever
    /// wrote it, the session that owns it as its file records it (see
    /// [`owning_session`]). A run whose session job is gone is
    /// `SessionOpenFailed`: the choice that applies cannot be found.
    async fn choosing_session(
        &self,
        parent: &SessionId,
        writer: Option<&JobId>,
    ) -> Result<Choosing, RpcError> {
        let Some(writer) = writer
            .cloned()
            .or_else(|| self.jobs.last_run_writing(parent))
        else {
            let parent = parent.clone();
            return store_blocking(FIND_OWNER, move || owning_session(parent)).await;
        };
        let under = self.jobs.runs_under(&writer).ok_or_else(|| {
            RpcError::new(
                ErrorCode::SessionOpenFailed,
                format!(
                    "could not find the session whose turn runs job {writer}, which writes or wrote {parent}, so not what it chose for the sessions it starts"
                ),
            )
        })?;
        Ok(Choosing {
            id: under.session,
            saved_in: None,
        })
    }

    /// What `choosing` chose for the sessions it starts, as it is now: from
    /// its feed while it is loaded, as it is while its turn or that of one
    /// of its subagents runs, else from its file, or, for a session an agent
    /// runs, its folder, in the workspace the walk found it in, if it did.
    /// A session nothing is saved under chose
    /// nothing. A choice its file keeps but this rho cannot read is a mode
    /// this rho does not know, which the new session refuses to open in: it
    /// may be stricter than the config.
    async fn chosen_by(
        &self,
        choosing: &Choosing,
    ) -> Result<wire::StartedSessionDefaults, RpcError> {
        let loaded = self.loaded().get(&choosing.id).cloned();
        if let Some(session) = loaded {
            return Ok(session.feed.started_session_defaults());
        }
        let Choosing { id, saved_in } = choosing.clone();
        let saved = store_blocking(READ_CHOICE, move || {
            let cwd = match saved_in {
                Some(cwd) => cwd,
                None => match StoredSession::workspace_of(id.as_str())? {
                    Some(cwd) => cwd,
                    None => return Ok(None),
                },
            };
            acp_turns::started::saved_by_id(&cwd, id.as_str()).map(Some)
        })
        .await?;
        Ok(saved
            .as_ref()
            .map(options::started_session_defaults)
            .unwrap_or_default())
    }
}

/// What a failed read of a starting session's choice could not do.
const READ_CHOICE: &str =
    "read what the session that starts this one chose for the sessions it starts";

/// What a failed walk of [`owning_session`] could not do.
const FIND_OWNER: &str = "find the session that owns the subagent that starts this one";

/// The session whose choice applies to a session `parent` starts when no
/// job of this daemon ever wrote `parent`: `parent` itself, unless its file
/// records it as a subagent's session, whose parent the file names, with
/// its workspace (the one a delete cascades over), followed up to the first
/// session that is no subagent's. That one a person or session control
/// opened. A parent nothing is saved under, or whose file records no owner
/// (a workflow node's session, a subagent of a session that had saved
/// nothing yet), is its own. An owner a file names but that cannot be read
/// fails, so the `new` fails rather than open the session on the config's.
/// Blocking.
fn owning_session(parent: SessionId) -> anyhow::Result<Choosing> {
    let Some(cwd) = StoredSession::workspace_of(parent.as_str())? else {
        return Ok(Choosing {
            id: parent,
            saved_in: None,
        });
    };
    let mut session = SessionTarget::new(parent.as_str(), cwd);
    let mut seen = std::collections::HashSet::new();
    loop {
        let Some(owner) = StoredSession::subagent_parent_by_id(&session.cwd, &session.id)
            .with_context(|| format!("could not read which session owns {}", session.id))?
        else {
            return Ok(Choosing {
                id: SessionId::from_string(session.id)?,
                saved_in: Some(session.cwd),
            });
        };
        anyhow::ensure!(
            seen.insert(session.id.clone()),
            "the subagent sessions above {} name each other as their parent",
            session.id
        );
        session = owner;
    }
}

/// Opens the new session `turns` runs with `options`, checked already, and
/// in the mode its client `asked` for, which it opened in: each kept with
/// it, so a reopen runs with them. With neither, it keeps the agent's
/// defaults and writes nothing.
fn open_with(
    turns: &mut super::acp_turns::AcpTurns,
    options: crate::runtime_options::RuntimeOptions,
    asked: Option<crate::permission::PermissionMode>,
) -> Result<(), RpcError> {
    let kept = match (options.is_empty(), asked) {
        (true, None) => return Ok(()),
        // Keeps the mode it runs in with them.
        (false, _) => turns.set_runtime_options(options),
        (true, Some(_)) => turns.keep_settings(),
    };
    kept.map_err(|error| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("could not keep the session's settings: {error:#}"),
        )
    })
}

#[cfg(test)]
#[path = "new_tests.rs"]
mod tests;
