//! A start snapshots one choice before worktree setup or agent binding.
//! Admission can veto a stale permission mode, never mix in a new one.
//! A subagent or workflow starts under the session owning the run. Without
//! job history we trace subagent ownership in the saved files instead.
//! `choices.rs` follows local starters from there. Only a missing parent
//! without a saved copy uses the config; an unreadable one fails the start.

use std::{future::Future, path::Path, pin::Pin};

use anyhow::Context as _;
use rho_protocol::{
    self as wire,
    display::{
        NotificationCard, NotificationDelivery, NotificationOutcome, NotificationPreview,
        NotificationSubject, NotificationTone, NotificationVisibility,
    },
    ErrorCode, RpcError, SessionNewParams, SessionNewQuery, SessionNewResponse,
};
use rho_sdk::SessionId;

use super::{
    acp_turns::{self, StartedAs},
    configure::{
        check_agent_model, parse_permission_mode, set_up_new_session, set_up_started_agent_session,
        AgentModel, NewModel,
    },
    engine::Engine,
    grant::{self, OpenWith},
    mode_cap,
    open::{config_for_new, open_session, Opening, OpensOn, OpensUnder},
    open_agent::bind_external,
    open_failed::{open_failed, ModeUnsupported},
    reopen,
    reopen::FirstTurn,
    started_agent::{Names, RuntimeFrom, StartRequest, StartersModel},
    store::store_blocking,
    worktree_repos::{self, needs_programs, NotOpened, ReadOn},
    Admission, JobId, JobRecord, Keeping, SessionJob, SessionJobRecord, Sessions,
};
use crate::app::{
    daemon_host::{runtimes, wire::session_to_wire},
    daemon_http::device_pair::machine_name,
};
use rho_bot::paths::BotPlace;
use rho_other_agents::{
    agent_runtime::AgentRuntime, grant_limits::ModeCap, permission::PermissionMode,
};
use rho_sessions::{
    agent::SessionAge,
    app::{
        agent_binding::{root_host_tools, AgentBinder, ExternalAgent, LaunchTools},
        session_address::Addressed,
        session_runtime::StartedSessionDefaults,
    },
    display_transcript::NotificationRow,
};
use rho_sessions::{
    session::{Session as StoredSession, SessionTarget},
    session_environment::SessionEnvironment,
    workspace::{HooksSaid, ProjectTrust},
    worktree::Allowed,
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
        .and_then(rho_sessions::agent::session_agent_runtime);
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
    global: &rho_sessions::config::Config,
    with: &OpenWith,
) -> anyhow::Result<ExternalAgent> {
    let id = match agent {
        Some(agent) if runtime.session_agent() != Some(agent) => agent.to_owned(),
        _ => return worktree_agent(runtime, global, with),
    };
    let (workspace, config) = (workspace.to_path_buf(), global.clone());
    let environment = SessionEnvironment::new(with.environment.clone());
    rho_other_agents::read_worker::read_off_workers(move || {
        bind_external(&workspace, &config, &id, runtime, &environment)
    })
    .await?
}

/// Bind only the embedded session agent. Even an untrusted catalog lookup
/// reads plugin manifests from a checkout the session won't run in.
fn worktree_agent(
    runtime: AgentRuntime,
    config: &rho_sessions::config::Config,
    with: &OpenWith,
) -> anyhow::Result<ExternalAgent> {
    let definition = runtime
        .session_agent()
        .and_then(rho_sessions::agent::builtin_definition)
        .context("missing built-in session agent")?;
    AgentBinder::bind_session(
        definition.into(),
        (runtime, SessionAge::New),
        root_host_tools(config, LaunchTools::All),
        config,
        rho_sessions::credential_store::credentials(&with.environment).as_ref(),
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

/// The mode chosen for the sessions `choosing` starts, refused when this rho
/// does not know it.
fn readable_mode(
    choosing: &SessionId,
    mode: wire::PermissionMode,
) -> Result<PermissionMode, RpcError> {
    PermissionMode::try_from(mode)
        .map_err(|_| choice_refused(choosing, "in the permission mode", UNREADABLE_CHOICE))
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

/// The session whose choice applies to the sessions a parent starts, as
/// [`Sessions::choosing_session`] finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Choosing {
    id: SessionId,
    owner: Owner,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Owner {
    Job,
    Saved(std::path::PathBuf),
    Missing,
}

/// Who opens a new session here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum Opener {
    /// A client of this daemon. A `started_by` or `started_by_machine` it
    /// sends is ignored: only a linked machine names what started it.
    Client,
    /// A linked machine, naming what on it starts the session.
    LinkedMachine(RemoteStarter),
    /// A trigger, with nobody there to wait for it.
    Trigger,
    /// A yes to work of the bot, with nobody there to wait for it. A person
    /// says it, so the project's hooks go by the setting alone, not by the
    /// private chat the work is started from, which trusts no project.
    ApprovedWork,
    /// The machine's bot, for the session that talks in this place.
    Bot(rho_bot::paths::BotRoot, BotPlace),
}

impl Opener {
    /// How the turns of a session it opens get under way, `parented` when
    /// it names a parent here. Every session a linked machine opens shares
    /// the agent budget, as one a session here started does: a linked
    /// machine reaches no further past that budget than its agents here
    /// would.
    fn admission(&self, parented: bool) -> Admission {
        match self {
            Self::LinkedMachine(_)
            | Self::Trigger
            | Self::ApprovedWork
            | Self::Bot(_, BotPlace::Channel(_)) => Admission::SharedBudget,
            // Its owner waits for it, as in any session of theirs.
            Self::Bot(_, BotPlace::Chat) => Admission::Immediate,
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
    OpensIn(rho_other_agents::permission::PermissionMode),
    /// It opens as unasked, then is put in this one, which may be no more
    /// permissive than that ([`Sessions::hold_to_asked`]), as a linked
    /// machine changes no session's mode.
    HeldTo(rho_other_agents::permission::PermissionMode),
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
    /// checkout with the same choice.
    fn check_worktree_modes(
        agent: ExternalAgent,
        with: &OpenWith,
        started: bool,
        opens_in: Option<PermissionMode>,
        inherited: Option<(&SessionId, Option<wire::PermissionMode>)>,
    ) -> Result<(), RpcError> {
        let started = StartedAs::of(started, agent.agent().definition().starter_hears);
        let attendance = acp_turns::attendance(started, acp_turns::Opener::of(&with.grant));
        let agent = agent.attended_as(attendance);
        if let Some((choosing, Some(mode))) = inherited {
            let mode = readable_mode(choosing, mode)?;
            apply_started_mode(choosing, Some(mode), opens_in, |mode| agent.admits(mode))?;
            if opens_in.is_none() {
                return Ok(());
            }
        }
        let mode = opens_in.unwrap_or(agent.permission_mode());
        agent
            .admits(mode)
            .map_err(|error| open_failed(ModeUnsupported::of(&agent, mode, &error).into()))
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
        let is_linked = matches!(opener, Opener::LinkedMachine(_));
        match self.try_open_new(query, opener).await {
            Err(NotOpened::NeedsPrograms(needs)) if is_linked => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::new", error = %needs, "opened no session for a linked machine");
                let read_on = ReadOn::Linked {
                    this: machine_name(),
                };
                let why = needs_programs(&needs, &read_on);
                Err(RpcError::new(ErrorCode::SessionOpenFailed, why))
            }
            opened => Ok(opened?),
        }
    }

    /// [`Self::open_new_for`], telling why it did not open.
    pub(super) async fn try_open_new(
        &self,
        query: SessionNewQuery,
        opener: Opener,
    ) -> Result<SessionNewResponse, NotOpened> {
        let (started_by, started_by_machine) = match &opener {
            Opener::LinkedMachine(RemoteStarter::Session(session)) => (Some(session.clone()), None),
            Opener::LinkedMachine(RemoteStarter::Machine(machine)) => (None, Some(machine.clone())),
            Opener::LinkedMachine(RemoteStarter::Unnamed)
            | Opener::Client
            | Opener::Trigger
            | Opener::ApprovedWork
            | Opener::Bot(..) => (None, None),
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
            worktree_repos: repos,
            unattended,
            ..
        } = query;
        if !worktree && !repos.is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "`worktree_repos` names repositories to add worktrees of, but `worktree` is not set",
            )
            .into());
        }
        let runtime_options =
            rho_other_agents::runtime_options::RuntimeOptions::from(runtime_options);
        let permission_mode = permission_mode.map(parse_permission_mode).transpose()?;
        let asked = match (permission_mode, &opener) {
            (None, _) => AskedMode::Unasked,
            (
                Some(mode),
                Opener::Client | Opener::Trigger | Opener::ApprovedWork | Opener::Bot(..),
            ) => AskedMode::OpensIn(mode),
            (Some(mode), Opener::LinkedMachine(_)) => AskedMode::HeldTo(mode),
        };
        let opens_in = match asked {
            AskedMode::OpensIn(mode) => Some(mode),
            AskedMode::Unasked | AskedMode::HeldTo(_) => None,
        };
        // Until it is loaded and held to its cap.
        let _open = self.begin_open();
        self.refuse_when_stopping()?;
        let (workspace, opening_in) = self.workspace_to_open(&cwd)?;
        self.check_bot_folder(workspace.path(), &opener)?;
        self.refuse_half_back(workspace.path())?;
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
        // One value for preflight, binding and setup, even across awaits.
        let chosen = match &choosing {
            Some(choosing) => Some(self.chosen_by(choosing).await?.unwrap_or_default()),
            None => None,
        };
        // The running job limits what this start can grant. The starter
        // recorded for inheritance can also come from a completed run
        // or a saved session, even when no job is writing it now.
        let starter = parent_job
            .as_ref()
            .and_then(|job| self.jobs.runs_under(job));
        let local_starter = choosing
            .as_ref()
            .filter(|choice| choice.owner != Owner::Missing)
            .map(|choice| choice.id.clone());
        let opening = grant::opening(
            grant::asked(grant, &environment)?,
            starter.as_ref().map(|starter| &starter.grant),
        );
        let mut with = OpenWith::under(opening, &environment, setup)?;
        if let Some(starter) = choosing.as_ref().filter(|_| opener != Opener::ApprovedWork) {
            self.limit_hooks_to(&starter.id, &mut with);
        }
        // Nobody sees a warning in a session a trigger, a yes to the bot or
        // a linked machine starts, or in one its client, or the bot, says so of.
        match (&opener, &choosing) {
            (Opener::Trigger | Opener::ApprovedWork | Opener::LinkedMachine(_), _) => {
                with = with.watched_like(None)
            }
            (Opener::Client, Some(starter)) => {
                let starter = self.loaded().get(&starter.id).cloned();
                with = with.watched_like(starter.as_deref());
            }
            (Opener::Client | Opener::Bot(..), _) if unattended => with = with.watched_like(None),
            (Opener::Client | Opener::Bot(..), _) => {}
        }
        // Checked before anything opens, against the cap the session opens
        // under, as a prompt of a session running above it is refused; its
        // runtime checks it as the session opens (below), as it checks a
        // mode change.
        if let (Some(mode), Some(cap)) = (permission_mode, with.grant.scope.max_mode) {
            mode_cap::refuse_asked(mode, cap)?;
        }
        // What decides the runtime of a session another starts, and what it
        // takes from its starter.
        let started_agent = match (&choosing, &chosen) {
            (Some(choosing), Some(chosen)) => {
                let request = StartRequest {
                    workspace: workspace.path(),
                    agent: agent.as_deref(),
                    trust: rho_sessions::workspace::ProjectTrusts::from_ambient(&with.environment),
                    choosing: &choosing.id,
                    chosen: chosen.runtime,
                    names: match (&with.setup.model, &runtime) {
                        (Some(_), _) => Names::Model,
                        (None, Some(runtime)) => Names::Runtime(*runtime),
                        (None, None) => Names::Neither,
                    },
                };
                Some(self.started_agent(request).await)
            }
            _ => None,
        };
        let runtime_from = started_agent
            .as_ref()
            .map_or(RuntimeFrom::Request, |started| started.runtime_from);
        let (agent, engine) = runtime_agent(runtime.or(runtime_from.runtime()), agent)?;
        // Refused now, as `rho/runtime/list` tells the client it would be,
        // whether `runtime` or `agent` chose the runtime, rather than by
        // the session's first turn, which may wait for a slot first; and
        // before a worktree is added for it. A runtime the starting session
        // chose fails the same way, naming the choice, rather than open the
        // session on rho's loop.
        if let Some(reason) = runtimes::unavailable(engine, &with.environment) {
            let decided_by = choosing
                .as_ref()
                .and_then(|choosing| runtime_from.decided_by(&choosing.id));
            let message = match decided_by {
                Some(decided_by) => format!(
                    "could not open the session on {}, {decided_by}: {reason}",
                    engine.display_name()
                ),
                None => format!("could not open session: {reason}"),
            };
            return Err(RpcError::new(ErrorCode::SessionOpenFailed, message).into());
        }
        runtimes::check_runtime_options(engine, &runtime_options)
            .map_err(|error| RpcError::new(ErrorCode::InvalidParams, error))?;
        if let Some(asked) = &with.setup.model {
            check_agent_model(engine, asked)?;
        }
        let global = config_for_new(&self.settings).await?;
        if let (Some(started), Some(choosing)) = (&started_agent, &choosing) {
            started.check_runs_on(engine, &choosing.id, &global.internal_agents)?;
        }
        // Build in the mode the session will run in: its runtime may not
        // take the default.
        let chosen_mode = match (opens_in, &choosing, &chosen) {
            (None, Some(choosing), Some(chosen)) => chosen
                .permission_mode
                .map(|mode| readable_mode(&choosing.id, mode))
                .transpose()?,
            _ => None,
        };
        let persons_own =
            matches!(opener, Opener::Client) && with.grant.is_root() && choosing.is_none();
        // Added last, once the request is otherwise sound: a failed open
        // removes it again, which takes as long.
        let (workspace, made, opening_worktree) = match worktree {
            false => (workspace, None, None),
            true => {
                if engine != AgentRuntime::Rho {
                    let agent = agent.as_deref();
                    let bound = worktree_external(agent, engine, workspace.path(), &global, &with)
                        .await
                        .map_err(open_failed)?;
                    Self::check_worktree_modes(
                        bound,
                        &with,
                        local_starter.is_some() || started_by.is_some(),
                        opens_in,
                        choosing
                            .as_ref()
                            .zip(chosen.as_ref())
                            .map(|(owner, choice)| (&owner.id, choice.permission_mode)),
                    )?;
                }
                let start = rho_sessions::worktree::Start::of(global.worktree_from_remote);
                let allowed = match persons_own {
                    true => Allowed::All,
                    false => {
                        let trust = ProjectTrust::of_hooks_setting(global.trust_project_hooks);
                        let mode = match &opener {
                            // The one the yes was for, whatever the chat
                            // it was said in runs in by now.
                            Opener::ApprovedWork => opens_in,
                            // As its starter lets it. In what mode it opens,
                            // only its config in the worktree says.
                            Opener::Client
                            | Opener::LinkedMachine(_)
                            | Opener::Trigger
                            | Opener::Bot(..) => {
                                parent.as_ref().and_then(|id| self.loaded_mode(id))
                            }
                        };
                        rho_sessions::permission_policy::worktree_programs(
                            with.hooks.decide(trust),
                            mode,
                        )
                    }
                };
                let found = self
                    .folder_repos()
                    .look(self.forges(), workspace.path())
                    .await;
                let (root, named) = (&self.worktrees.root, &repos);
                let stopping = &self.stopping;
                let added = worktree_repos::add_for_session(
                    root, &workspace, &found, named, start, allowed, stopping,
                )
                .await?;
                (added.workspace, Some(added.made), Some(added.opening))
            }
        };
        // The model its starter runs on, for an agent that opens on it.
        let starters = started_agent
            .as_ref()
            .and_then(|started| started.starters_on(engine));
        // A model the client names, else its starter's for an agent that
        // opens on it, else the one the starting session chose for rho's
        // loop, which the session switches to once it opens all the same
        // (below). An agent on another runtime takes the model its client
        // named, or else its chosen one, once it opened.
        let opens_on = match (engine, &with.setup.model, starters, chosen.as_ref()) {
            (AgentRuntime::Rho, Some(asked), ..) => Some(OpensOn::Asked(asked.clone())),
            (AgentRuntime::Rho, None, Some(StartersModel::Rho(model)), _) => {
                Some(OpensOn::Starters(model.clone()))
            }
            (AgentRuntime::Rho, None, None, Some(chosen)) if chosen.runtime.is_none() => {
                chosen.model.clone().map(OpensOn::Chosen)
            }
            _ => None,
        };
        let new_model = match (&with.setup.model, &opens_on) {
            (Some(asked), _) => NewModel::Asked(asked),
            (None, Some(OpensOn::Starters(_))) => NewModel::Starters,
            (None, Some(OpensOn::Asked(_) | OpensOn::Chosen(_)) | None) => NewModel::Chosen,
        };
        let job = JobId::generate();
        let _opening_choice = match &local_starter {
            Some(_) => Some(self.choices.opening.read().await),
            None => None,
        };
        // Once opened it would be refused all the same, and hold the stop.
        if let Err(stopping) = self.refuse_when_stopping() {
            return Err(worktree_repos::undo(stopping, made.as_ref()).await.into());
        }
        let opened = open_session(
            Opening::New {
                workspace,
                agent,
                runtime: engine,
                started_by: local_starter,
                model: opens_on,
                asked_mode: opens_in,
                chosen_mode,
                cap: match asked {
                    AskedMode::HeldTo(mode) => Some(ModeCap(mode)),
                    AskedMode::Unasked | AskedMode::OpensIn(_) => with.grant.scope.max_mode,
                },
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
        .map_err(|error| match (chosen_mode, &choosing) {
            (Some(_), Some(choosing))
                if error.error_code() == Some(ErrorCode::PermissionModeUnsupported) =>
            {
                choice_refused(&choosing.id, "in the permission mode", &error.message)
            }
            _ => error,
        });
        let mut opened = match opened {
            Ok(opened) => opened,
            Err(error) => return Err(worktree_repos::undo(error, made.as_ref()).await.into()),
        };
        let started = choosing.as_ref().map(|owner| &owner.id).zip(chosen);
        let asked_model = with.setup.model.as_ref().map(|asked| &asked.model);
        let set_up = match (started, &mut opened.engine) {
            (started, Engine::Rho(runtime)) => {
                set_up_new_session(runtime, &opened.config, started, new_model, opens_in)
                    .await
                    .and_then(|()| runtime.check_model_prompt().map_err(open_failed))
            }
            (Some((choosing, chosen)), Engine::Acp(turns)) => {
                let model = match (asked_model, starters) {
                    (Some(_), _) => AgentModel::Asked,
                    (None, Some(StartersModel::ClaudeCode(model))) => AgentModel::Starters(model),
                    (None, Some(StartersModel::Rho(_)) | None) => AgentModel::Chosen,
                };
                set_up_started_agent_session(turns, engine, choosing, chosen, model, opens_in)
                    .and_then(|()| open_with(turns, asked_model, runtime_options, opens_in))
            }
            (None, Engine::Acp(turns)) => {
                open_with(turns, asked_model, runtime_options, opens_in).and_then(|()| {
                    match (&opener, with.grant.is_root()) {
                        // A person's own session, which nothing started.
                        (Opener::Client, true) => keep_own_runtime(turns, engine),
                        (Opener::Client, false)
                        | (
                            Opener::LinkedMachine(_)
                            | Opener::Trigger
                            | Opener::ApprovedWork
                            | Opener::Bot(..),
                            _,
                        ) => Ok(()),
                    }
                })
            }
        };
        if let Err(error) = set_up {
            // Never added, so nothing else holds the runtime.
            opened.engine.discard_new().await;
            return Err(worktree_repos::undo(error, made.as_ref()).await.into());
        }
        if let Engine::Rho(runtime) = &mut opened.engine {
            if persons_own
                && with.hooks == HooksSaid::Nothing
                && opened.global.trust_project_hooks.is_none()
                && rho_sessions::hooks::project_may_have_hooks(runtime.cwd())
            {
                runtime.card_with_next_turn(hooks_off_card());
            }
        }
        let session = opened.engine.session_id().clone();
        let cap = with.grant.scope.max_mode;
        let record = JobRecord {
            admission: opener.admission(/*parented*/ parent.is_some()),
            parent_address: started_by
                .or_else(|| parent.filter(|_| parent_job.is_none()).map(Addressed::Here)),
            parent: parent_job,
            started_by_machine,
            keeping: match opened.engine.persistence() {
                rho_sessions::session::SessionPersistence::Saved => Keeping::Stored,
                rho_sessions::session::SessionPersistence::Ephemeral => Keeping::MemoryOnly,
            },
            // A session that opens under a limit keeps it: no later
            // prompt widens it (#1796).
            grant_limit: (!with.grant.is_root()).then(|| with.grant.clone()),
            grant: with.grant,
            worktree: made.as_ref().map(|made| made.worktree.clone()),
            worktree_repos: made
                .as_ref()
                .map(|made| made.repos().to_vec())
                .unwrap_or_default(),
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
            .await;
        let added = match added {
            Ok(added) => added,
            Err(error) => return Err(worktree_repos::undo(error, made.as_ref()).await.into()),
        };
        // The session's job names its workspace now.
        drop((_opening_choice, opening_in));
        tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::new", %session, %job, "opened session");
        let mut opened = SessionNewResponse {
            session: session_to_wire(session),
            options: added.feed.options(),
            worktree: made.as_ref().map(|made| made.worktree.clone()),
        };
        let held = match (asked, cap) {
            // Within the cap already, and a mode no more permissive than
            // the session opened in, so within it too.
            (AskedMode::HeldTo(mode), _) => self.hold_to_asked(&mut opened, mode).await,
            (AskedMode::Unasked | AskedMode::OpensIn(_), Some(cap)) => {
                self.hold_to_cap(&mut opened, cap).await
            }
            (AskedMode::Unasked | AskedMode::OpensIn(_), None) => Ok(()),
        };
        drop(opening_worktree);
        if let Err(error) = held {
            let undone = self.undo_opened(error, &opened.session, &job, made.as_ref());
            return Err(undone.await.into());
        }
        Ok(opened)
    }

    /// Has a request an agent sent, `with`, leave hooks to the setting only
    /// if `session` last opened with hooks trust: its starter for a new
    /// session, itself for a prompt. The app that opened that one may have a
    /// switch of its own that is off, which the agent cannot tell.
    pub(super) fn limit_hooks_to(&self, session: &SessionId, with: &mut OpenWith) {
        let trusted = || {
            self.job_writing(session)
                .and_then(|job| self.jobs.get(&job)?.opening)
                .is_some_and(|opening| opening.trusts_hooks())
        };
        if with.hooks == HooksSaid::Nothing && !trusted() {
            with.hooks = HooksSaid::Trust(ProjectTrust::Untrusted);
        }
    }

    /// The job writing `session`, a new session's parent (#1714): the one
    /// under way, as the turn of a session that starts another is, else the
    /// latest job of its turns. `None` for a session no job of this daemon
    /// writes, such as one an in-process rho runs.
    pub(super) fn job_writing(&self, session: &SessionId) -> Option<JobId> {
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
            owner: Owner::Job,
        })
    }

    /// A linked start must have a real starter. Its choice, unlike the
    /// starter itself, may be empty.
    pub(in crate::app::daemon_host) async fn linked_child_mode(
        &self,
        starter: &wire::SessionId,
    ) -> Result<Option<PermissionMode>, RpcError> {
        Ok(self.chosen_for_children(starter).await?.0)
    }

    /// The mode and the runtime chosen for the sessions `starter` starts.
    pub(super) async fn chosen_for_children(
        &self,
        starter: &wire::SessionId,
    ) -> Result<(Option<PermissionMode>, Option<wire::AgentRuntime>), RpcError> {
        let parent = reopen::parse_session(starter)?;
        let writer = self.job_writing(&parent);
        let choosing = self.choosing_session(&parent, writer.as_ref()).await?;
        let chosen = self.chosen_by(&choosing).await?.ok_or_else(|| {
            RpcError::new(
                ErrorCode::SessionOpenFailed,
                format!(
                    "could not find session {} to read its child settings",
                    choosing.id
                ),
            )
        })?;
        let mode = chosen
            .permission_mode
            .map(|mode| readable_mode(&choosing.id, mode))
            .transpose()?;
        Ok((mode, chosen.runtime))
    }

    async fn chosen_by(
        &self,
        choosing: &Choosing,
    ) -> Result<Option<wire::StartedSessionDefaults>, RpcError> {
        let cwd = match &choosing.owner {
            Owner::Saved(cwd) => Some(cwd.clone()),
            Owner::Job | Owner::Missing => None,
        };
        self.resolve_start(&choosing.id, cwd).await
    }
}

/// Shown once in a person's new session whose project has hooks, while nobody
/// chose whether to trust projects' hooks.
fn hooks_off_card() -> NotificationRow {
    let card = NotificationCard {
        title: "Project hooks are off (.rho/hooks.toml)".to_owned(),
        sender: "Rho".to_owned(),
        recipient: "you".to_owned(),
        delivery: NotificationDelivery::Received,
        tone: NotificationTone::Neutral,
        preview: NotificationPreview::default(),
        visibility: NotificationVisibility::Conversation,
        reference: None,
        subtitle: Some("\"Trust projects' hooks\" was never set".to_owned()),
        body: String::new(),
        output: None,
        details: Vec::new(),
    };
    NotificationRow::single(
        card,
        NotificationSubject::ProjectHooks,
        NotificationOutcome::NotLoaded,
    )
}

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
            owner: Owner::Missing,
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
                owner: Owner::Saved(session.cwd),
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

/// Opens the new session `turns` runs on the `model` its client named and
/// with `options`, both checked already, and in the mode its client `asked`
/// for, which it opened in: each kept with it, so a reopen runs with them.
/// With none, it keeps what it has and writes nothing.
fn open_with(
    turns: &mut super::acp_turns::AcpTurns,
    model: Option<&wire::ModelRef>,
    options: rho_other_agents::runtime_options::RuntimeOptions,
    asked: Option<rho_other_agents::permission::PermissionMode>,
) -> Result<(), RpcError> {
    let on_model = match model {
        Some(model) => turns.set_model(model.model.clone()),
        None => Ok(()),
    };
    let kept = on_model.and_then(|()| match (options.is_empty(), asked) {
        (true, None) => Ok(()),
        // Keeps the mode it runs in with them.
        (false, _) => turns.set_runtime_options(options),
        (true, Some(_)) => turns.keep_settings(),
    });
    kept.map_err(|error| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("could not keep the session's settings: {error:#}"),
        )
    })
}

/// Has the sessions `turns`, an agent of rho's a person opened on `engine`,
/// another runtime, starts open there too, as its own choice for them, so
/// what a lead starts runs where the lead does until a person chooses
/// otherwise. Its mode is not copied. A runtime's own agent chooses
/// nothing, as before.
fn keep_own_runtime(
    turns: &mut super::acp_turns::AcpTurns,
    engine: AgentRuntime,
) -> Result<(), RpcError> {
    if engine.session_agent() == Some(turns.agent_id()) {
        return Ok(());
    }
    turns
        .keep_started_sessions(StartedSessionDefaults {
            runtime: engine,
            ..StartedSessionDefaults::default()
        })
        .map_err(|error| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("could not keep what the sessions it starts open on: {error:#}"),
            )
        })
}

#[cfg(test)]
#[path = "new_tests.rs"]
mod tests;
