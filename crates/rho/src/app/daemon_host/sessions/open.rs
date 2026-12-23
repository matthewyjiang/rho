//! Opening a session: a new one, or one saved earlier, which the daemon
//! reopens as the agent it was saved as (#1661). The config is the user's
//! global config as it is when the session is opened, so a config edit
//! applies to the next session opened without a daemon restart; a session
//! already open keeps its config until it reopens. A new session fails to
//! open on a config that does not load, rather than run on the last good
//! values; a reopened one, which a person may be in the middle of, runs on
//! them. The
//! agents and instructions are those of the session's workspace, as `rho`
//! launched there would find them.
//!
//! A new session runs as the agent its client names, else the default
//! agent, with the configured model, reasoning, fast mode, and permission
//! mode; one opened under a `parent` then takes the permission mode and
//! model a person chose for the sessions its choosing session starts (see
//! `new.rs`). A reopened one runs as the agent it was saved as, which must still
//! be defined as it was, and with the settings a client last chose for it
//! (`rho/session/configure`), else the configured ones. Either way it takes
//! the setup of the request that opens it, on top of the directories and
//! parts left out its file keeps (see `setup.rs`). Its host answers
//! approvals and questions (both reach the daemon as turn events), its
//! children run in the daemon on the daemon-wide budget, each a child job
//! of the session's (see `subagents.rs`), unless its setup has the client's
//! host run them as its own threads, and an MCP server's browser login
//! is refused rather than left waiting for a terminal nobody watches.
//! A session whose model has no usable credentials opens only when its
//! setup's `sign_in` is `later`, signed out as the TUI starts; otherwise
//! the open fails with `SignInRequired`.
//!
//! A fork (`rho/session/fork`) opens new, from the saved session it forks:
//! as the agent that session was saved as, with the parts it leaves out and
//! the directories it adds, its conversation as last saved, and its
//! settings, then in supervised mode (see `fork.rs`).
//!
//! The session's processes, MCP servers, hooks, OpenAPI sources, CLI agents,
//! and workflow runs use its client's environment, not the daemon's (#1659):
//! the opening client's, then each prompting client's (see
//! [`session_environment`]). Its project trust (`RHO_TRUST_PROJECT_*`) is
//! the opening client's for as long as the daemon has it loaded (#1779).

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::{ClientEnvironment, ErrorCode, RpcError, SessionSetup};

use super::{
    super::{jobs::JobId, settings::ConfigStore, subagents::Subagents},
    acp_background, acp_tools,
    acp_turns::{self, Opener, StartedAs},
    agent_fit,
    budget::ModelSlot,
    engine::Engine,
    open_failed::open_failed,
    pull_request_wake::PullRequestWake,
    setup::{Base, Setup},
    Owner,
};
use crate::{
    agent::{
        session_agent_runtime, AgentCapabilities, AgentCatalog, AgentRuntime, SessionAge,
        DEFAULT_AGENT_ID,
    },
    app::{
        agent_binding::{root_host_tools, AgentBinder, BoundAgent, ExternalAgent, LaunchTools},
        agent_reopen::{self, Instructions},
        cli_config::{settle_bound_config, ProviderRefreshStatus, SettledConfig},
        mesh::addressed::Addressed,
        peer_sessions::PeerInbox,
        prompt_content::PromptContext,
        session_assembly::SignIn,
        session_runtime::{
            ApprovalPolicy, BackgroundWait, CacheWarming, ChildAgents, HostCapabilities, IdleTurns,
            RunShape, SessionBuild, SessionLaunch, SessionOpening, SessionRole, SessionRuntime,
            SessionUse,
        },
        starter_report::StarterReport,
        subagent_pool::SubagentPool,
        tools_prompt::{ModelSettles, ToolSourceLoad},
    },
    browser::Browsers,
    browser::SessionBrowser,
    caller_context::CallerContext,
    config::Config,
    permission::PermissionMode,
    session::{SavedAgent, SavedRoot, Session as StoredSession},
    session_environment::{Ambient, SessionEnvironment},
    session_temp_dir::{self, SessionTempDir},
    tools::mcp::McpAuthorizationMode,
    workspace::{ProjectTrust, ProjectTrusts},
};

/// The directory a session works in: an existing directory, canonicalized
/// to the form its commands take as a working directory and other `rho`
/// processes name it by. Parsed once from the request's `cwd`.
pub(in crate::app::daemon_host) struct Workspace(PathBuf);

impl Workspace {
    /// The workspace `cwd`, the request's `param`, names. A relative path, a
    /// path that does not resolve, and one that is not a directory are
    /// invalid params, named by `param` in the error.
    pub(in crate::app::daemon_host) fn parse(param: &str, cwd: &Path) -> Result<Self, RpcError> {
        let invalid = |reason: String| {
            RpcError::new(
                ErrorCode::InvalidParams,
                format!("invalid {param} {}: {reason}", cwd.display()),
            )
        };
        if !cwd.is_absolute() {
            return Err(invalid("not an absolute path".to_owned()));
        }
        let path = crate::paths::canonicalize(cwd).map_err(|error| invalid(error.to_string()))?;
        if !path.is_dir() {
            return Err(invalid("not a directory".to_owned()));
        }
        Ok(Self(path))
    }

    pub(in crate::app::daemon_host) fn path(&self) -> &Path {
        &self.0
    }
}

/// The job a session opens under, and the session of another machine's
/// that started it through session control, if one did, which the job
/// records rather than the session's file.
pub(super) struct OpensUnder<'a> {
    pub(super) job: &'a JobId,
    pub(super) remote_starter: Option<rho_protocol::SessionAddress>,
}

/// What a session opens from.
pub(super) enum Opening {
    /// Nothing yet: a new session in `workspace`, running as agent `agent`,
    /// the default agent when `None`, on `runtime`, which session `started_by` started
    /// through session control, if one did, on `model` in place of the
    /// conversation model when one names it. A session an agent of another
    /// runtime runs opens in `permission_mode` in place of the mode its
    /// agent was bound in when its client asked for one; rho's loop takes
    /// it once the session opened (see `set_up_new_session`).
    New {
        workspace: Workspace,
        agent: Option<String>,
        runtime: AgentRuntime,
        started_by: Option<rho_sdk::SessionId>,
        model: Option<OpensOn>,
        permission_mode: Option<PermissionMode>,
    },
    /// The session saved here, opened in its own workspace as the agent it
    /// was saved as.
    Saved(StoredSession),
    /// A new fork of the session saved here, in that session's workspace
    /// as the agent it was saved as (see `fork.rs`).
    Fork(StoredSession),
}

impl Opening {
    pub(super) fn cwd(&self) -> &Path {
        match self {
            Self::New {
                workspace: Workspace(cwd),
                ..
            } => cwd,
            Self::Saved(stored) | Self::Fork(stored) => stored.cwd(),
        }
    }

    /// The session that started the session this opens through session
    /// control, as its file records, if one did. A fork is its person's
    /// own: its file records no starter, whoever started the session it
    /// forks.
    pub(super) fn starter(&self) -> anyhow::Result<Option<rho_sdk::SessionId>> {
        Ok(match self {
            Self::New { started_by, .. } => started_by.clone(),
            Self::Saved(stored) => stored
                .started_by()?
                .map(|starter| rho_sdk::SessionId::from_string(&starter))
                .transpose()?,
            Self::Fork(_) => None,
        })
    }
}

/// A model a new session opens on in place of the conversation model, so
/// it opens even while that is unset. `new.rs` switches the session to it
/// once it opens, as a client would, which an agent that names its own
/// model takes too.
pub(super) enum OpensOn {
    /// Its client's [`SessionSetup::model`]; one the session cannot run
    /// fails the open with `InvalidParams`.
    Asked(rho_protocol::SetupModel),
    /// The one the session that starts it chose for the sessions it starts.
    /// One that no longer resolves is left to the switch that follows,
    /// which reports it, unless the session's agent names its own model.
    Chosen(rho_protocol::ModelRef),
    /// The one the session that starts it runs on, for an agent with
    /// `session_model: starter`: taken as that session resolved it, as a
    /// saved session restores its own, since it runs it already.
    Starters(super::started_agent::RhoModel),
}

/// Puts on `config` the model the session `opening` opens on in place of
/// the conversation model: a new session's [`OpensOn`], or, while the
/// conversation model is unset, the model a saved session or the session a
/// fork starts from keeps as its own, which it then restores. Only binding
/// reads it, so its agent's checks and sign-in see the model it runs on.
async fn open_on_own_model(
    opening: &Opening,
    config: &mut Config,
    environment: &SessionEnvironment,
) -> anyhow::Result<()> {
    use crate::{
        app::session_options::{available_auths, resolve_model, AuthPick},
        config::AuthOrigin,
    };
    // Resolved as a switch from the conversation model, or from none.
    let current = config
        .conversation_model
        .as_ref()
        .map(crate::app::session_runtime::CurrentModel::from);
    let (model, auth, refusable) = match opening {
        Opening::New { model: None, .. } => return Ok(()),
        Opening::New {
            model: Some(OpensOn::Asked(asked)),
            ..
        } => (&asked.model, asked.auth.as_deref(), true),
        Opening::New {
            model: Some(OpensOn::Chosen(chosen)),
            ..
        } => (chosen, None, false),
        Opening::New {
            model: Some(OpensOn::Starters(starters)),
            ..
        } => {
            starters.apply_to(config);
            return Ok(());
        }
        Opening::Saved(stored) | Opening::Fork(stored) => {
            if config.conversation_model.is_some() {
                return Ok(());
            }
            if let Some(saved) = crate::app::session_runtime::saved_model(stored) {
                config.set_conversation_model(
                    saved.provider,
                    saved.model,
                    saved.auth,
                    AuthOrigin::Configured,
                );
            }
            return Ok(());
        }
    };
    // The empty reference the wire advertises while no model is set up
    // picks none, so binding reports that no model is set up.
    if current.is_none() && auth.is_none() && model.provider.is_empty() && model.model.is_empty() {
        return Ok(());
    }
    let auths = available_auths(environment.credentials()).await;
    let pick = auth.map_or(AuthPick::AnyOf(&auths), AuthPick::Named);
    match resolve_model(&model.provider, &model.model, current.as_ref(), pick) {
        Ok(selection) => {
            let origin = match auth {
                Some(_) => AuthOrigin::Configured,
                None => AuthOrigin::Inferred,
            };
            config.set_conversation_model(
                selection.provider,
                selection.model,
                selection.auth,
                origin,
            );
            Ok(())
        }
        Err(refused) if refusable => Err(refused.into()),
        Err(_) => Ok(()),
    }
}

/// What a request brings for the session it names, which applies only when
/// that request opens the session: a new session, or a saved one it
/// reopens. A session the daemon has loaded keeps what it opened with, so a
/// request for it leaves this unused.
pub(super) struct OpenWith {
    /// The environment the session's children start in.
    pub(super) environment: Ambient,
    /// The client's choices for the session.
    pub(super) setup: SessionSetup,
    /// What a turn the request starts may do through session control, which
    /// `environment` carries too (see `grant.rs`).
    pub(super) grant: CallerContext,
}

/// A session, open, and the config it runs with.
pub(super) struct OpenedSession {
    /// What runs its turns.
    pub(super) engine: Engine,
    /// The config the session was built with, which every prompt reads.
    pub(super) config: Config,
    /// The global config it was built from, before its agent's own.
    pub(super) global: Arc<Config>,
    /// The environment the session's children see, which each prompt
    /// replaces with its client's.
    pub(super) environment: SessionEnvironment,
    /// The setup the opening request brought, but its system prompt, which
    /// the session's file keeps: what the session reopens with when pull
    /// request news wakes it unloaded (see `pull_request_wake.rs`).
    pub(super) setup: SessionSetup,
    /// The session whose delete takes it: the one it forks, for a fork, new
    /// or reopened, or the one that started it, for a subagent's.
    pub(super) owner: Option<Owner>,
    /// Prompt context its next model turn sends (see `held_context.rs`):
    /// none from here; a new fork's opener sets its word to the model
    /// before adding it.
    pub(super) held_context: PromptContext,
    /// The session's way to the daemon's browser, shared with its browser
    /// tools, when the daemon has a browser (see `browser.rs`).
    pub(super) browser: Option<SessionBrowser>,
    /// The agent budget's say over the model requests of its turns, which
    /// every runtime it builds waits on (see `budget.rs`).
    pub(super) model_slot: Arc<ModelSlot>,
}

/// What a session is opened for.
enum Purpose<'a> {
    /// Running turns, signed in as `sign_in` says, with the opening
    /// request's `setup` and the daemon's `services`.
    Run {
        sign_in: SignIn,
        /// Boxed: a setup is several times the size of the rest.
        setup: Box<SessionSetup>,
        services: RunServices<'a>,
        /// Who opens it, which an agent of another runtime that runs the
        /// session asks what its policy leaves to a person.
        opener: Opener,
        /// The session of another machine's that started it through session
        /// control, if one did, which its file does not record.
        remote_starter: Option<rho_protocol::SessionAddress>,
    },
    /// Only reading what it saved.
    Read,
}

/// The daemon's services that a session it runs serves its tools from.
#[derive(Clone, Copy)]
pub(super) struct RunServices<'a> {
    pub(super) rho_home: &'a Path,
    pub(super) pull_requests: &'a PullRequestWake,
    /// `None` in a build without the browser.
    pub(super) browsers: Option<&'a Arc<Browsers>>,
}

/// The environment a client's `environment` gives a session's children:
/// exactly the client's variables; its [`SessionEnvironment`] keeps provider
/// credentials from its tools' processes. A variable no process
/// could be given is invalid params, naming it, so it fails the request
/// rather than every later command (#1659).
pub(in crate::app::daemon_host) fn session_environment(
    environment: &ClientEnvironment,
) -> Result<Ambient, RpcError> {
    let variables = environment
        .iter()
        .map(|(name, value)| {
            if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    format!(
                        "invalid environment variable {name:?}: a name must be nonempty without `=` or NUL, and a value without NUL"
                    ),
                ));
            }
            Ok((name.to_owned(), value.to_owned()))
        })
        .collect::<Result<_, _>>()?;
    Ok(Ambient::Client(Arc::new(variables)))
}

/// The global config a new session opens with: `config.toml` as it is
/// now. One that does not load is `SessionOpenFailed`, naming each problem,
/// rather than the last good values. Read before anything the open cannot
/// undo, such as adding the session's worktree.
pub(super) async fn config_for_new(settings: &ConfigStore) -> Result<Arc<Config>, RpcError> {
    settings
        .config_to_open()
        .await
        .map_err(|error| open_failed(error.into()))
}

/// The global config a saved session reopens with, to run or only to read:
/// the last that loaded, as its turns read while it stays loaded, so a hand
/// edit that broke `config.toml` does not break a conversation the daemon
/// unloaded while it sat idle. Fails only if none ever loaded.
pub(super) async fn config_for_saved(settings: &ConfigStore) -> Result<Arc<Config>, RpcError> {
    settings
        .agent_config()
        .await
        .map_err(|error| open_failed(error.into()))
}

/// Opens the session `opening` says, whose turns are job `job`, with what
/// `with` brings and `global`, read from `settings` by [`config_for_new`]
/// or [`config_for_saved`].
/// A new session's file is written with its first prompt. A setup the
/// session cannot take is invalid params (see `setup.rs`); any other
/// failure is `SessionOpenFailed`.
pub(super) async fn open_session(
    opening: Opening,
    with: &OpenWith,
    subagents: &Subagents,
    services: RunServices<'_>,
    settings: &ConfigStore,
    global: Arc<Config>,
    under: OpensUnder<'_>,
) -> Result<OpenedSession, RpcError> {
    let OpensUnder {
        job,
        remote_starter,
    } = under;
    let base = match &opening {
        Opening::New { .. } => Base::New,
        Opening::Saved(stored) => Base::Reopened(stored),
        Opening::Fork(parent) => Base::Forked(parent),
    };
    let setup = Setup::resolve(&with.setup, opening.cwd(), base)?;
    let opener = Opener::of(&with.grant);
    let sign_in = match with.setup.sign_in {
        rho_protocol::SignIn::Required => SignIn::Required,
        rho_protocol::SignIn::Later => SignIn::Optional,
    };
    open_runtime(
        opening,
        SessionEnvironment::new(with.environment.clone()),
        setup,
        Purpose::Run {
            sign_in,
            setup: Box::new(with.setup.clone()),
            services,
            opener,
            remote_starter,
        },
        subagents.pool_for(job.clone()),
        settings,
        global,
    )
    .await
    .map_err(open_failed)
}

/// The project trust `stored` is read under, which no client is there to
/// grant: none when the agents it was saved as are found without, so a
/// project file never stands in for an agent saved without trust; else the
/// project's agents and plugins, which a session saved as one of them
/// needs. A read only parses them: it starts no hooks, tool sources, or
/// turns.
fn reading_trust(stored: &StoredSession) -> anyhow::Result<ProjectTrusts> {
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

/// Opens `stored` only to read what it saved, its turns recorded on job
/// `job`: it starts none of its MCP servers, OpenAPI sources, or hooks, sees
/// no client's environment (see [`SessionEnvironment::for_reading`]), and
/// takes no setup but what its file keeps. Its agents are found under
/// [`reading_trust`], with [`config_for_saved`]. Fails as [`open_session`]
/// does.
pub(super) async fn open_to_read(
    stored: StoredSession,
    subagents: &Subagents,
    settings: &ConfigStore,
    job: &JobId,
) -> Result<OpenedSession, RpcError> {
    let project_trust = reading_trust(&stored).map_err(open_failed)?;
    let setup = Setup::resolve(
        &SessionSetup::default(),
        stored.cwd(),
        Base::Reopened(&stored),
    )?;
    let global = config_for_saved(settings).await?;
    open_runtime(
        Opening::Saved(stored),
        SessionEnvironment::for_reading(project_trust),
        setup,
        Purpose::Read,
        subagents.pool_for(job.clone()),
        settings,
        global,
    )
    .await
    .map_err(open_failed)
}

/// [`open_session`] and [`open_to_read`] once the setup resolved and
/// `global` was read from `settings`, for `purpose`. The session's children
/// share `subagent_pool`; its agent is found under `environment`'s project
/// trust (#1779).
async fn open_runtime(
    opening: Opening,
    environment: SessionEnvironment,
    setup: Setup,
    purpose: Purpose<'_>,
    subagent_pool: SubagentPool,
    settings: &ConfigStore,
    global: Arc<Config>,
) -> anyhow::Result<OpenedSession> {
    // A session opened to read takes no setup but what its file keeps.
    let (session_use, requested, services, opener, remote_starter) = match purpose {
        Purpose::Run {
            sign_in,
            setup,
            services,
            opener,
            remote_starter,
        } => (
            SessionUse::Run(sign_in),
            *setup,
            Some(services),
            Some(opener),
            remote_starter,
        ),
        Purpose::Read => (SessionUse::Read, SessionSetup::default(), None, None, None),
    };
    let cwd = &opening.cwd().to_path_buf();
    let config_path = settings.agent_path().to_path_buf();
    let rho_only = agent_fit::RhoOnly::of(&setup);
    let Setup {
        left_out,
        host_prompt,
        questions,
        surfaces,
        session_secret_asks,
        children,
        idle_turns,
        added_dirs,
        host_mcp,
        persistence,
        adds_to_saved,
    } = setup;
    // The config each session opens with publishes its custom providers to
    // the daemon, as each rho process publishes its own at startup.
    global.providers.activate()?;
    // And its credential store: `rho credential-store set` and an edit of
    // `config.toml` choose one from outside the daemon, as the way out of
    // an OS store it cannot reach. A store that cannot be opened fails the
    // credential reads below with the same error.
    if let Err(error) = crate::credential_store::activate_from_config(&global, &config_path) {
        tracing::warn!(error = %format!("{error:#}"), "could not open the credential store");
    }
    let mut config = (*global).clone();
    open_on_own_model(&opening, &mut config, &environment).await?;
    let available_tools = root_host_tools(
        &config,
        LaunchTools::from_flags(left_out.tools, left_out.subagents),
    );
    let (opening, agent, starter) = {
        let (config, available_tools, environment) =
            (config.clone(), available_tools.clone(), environment.clone());
        crate::credential_store::read_off_workers(move || -> anyhow::Result<_> {
            let starter = opening.starter()?;
            let cwd = opening.cwd();
            let agent = match &opening {
                Opening::New { agent, runtime, .. } => bind_agent(
                    cwd,
                    &config,
                    Wanted::Current(agent.as_deref().unwrap_or(DEFAULT_AGENT_ID)),
                    *runtime,
                    available_tools,
                    &environment,
                )?,
                Opening::Saved(stored) | Opening::Fork(stored) => {
                    bind_saved_agent(cwd, &config, stored, available_tools, &environment)?
                }
            };
            Ok((opening, agent, starter))
        })
        .await??
    };
    // A session another session started as an agent that reports to its
    // starter reports to it, and runs on the daemon's turns, whatever its
    // client asked. Its file decides on every open, so a reopen keeps them,
    // which a client's setup, never saved, could not: a prompt carries none.
    // One another machine's session started reports to that session, which
    // its job records instead.
    let starter = starter
        .map(Addressed::Here)
        .or(remote_starter.map(Addressed::There));
    let started = StartedAs::of(starter.is_some(), agent.definition().starter_hears);
    let starter_report = starter
        .filter(|_| started == StartedAs::Reporting)
        .map(StarterReport::to);
    let idle_turns = match starter_report {
        Some(_) => IdleTurns::Host,
        None => idle_turns,
    };
    // Whether the daemon wakes the idle session for its background results,
    // whatever runs its turns: it gates what news the session takes and
    // the tools that need a wake, for Rho's loop and an agent of another
    // runtime alike.
    let background_wait = BackgroundWait::of(children, idle_turns);
    // An agent on another runtime runs the session's turns itself, with
    // none of what Rho's loop builds below.
    let agent = match agent.into_external() {
        Ok(external) => {
            let (Some(opener), Some(services)) = (opener, services) else {
                anyhow::bail!("an agent's session is read from its journal, not opened");
            };
            if let Some(refused) = rho_only.refusal(external.runtime()) {
                anyhow::bail!("{refused}");
            }
            // Rho's tools the agent is served, from what the session's
            // config leaves it, as a Rho session's are. The daemon wakes it
            // for their results as it would a Rho session opened so, which
            // gates `watch_pull_request` and peer notices as below.
            // Shared with the served tools, which count the agent's activity
            // on it and take a slot back for a turn that lent it before each
            // answer to the agent (see `budget.rs`).
            let model_slot = Arc::new(ModelSlot::default());
            environment.use_daemon_dirs(services.rho_home, /*temp_dir*/ None)?;
            let tools = acp_tools::ToolsSetup {
                config: config.clone(),
                config_path: config_path.clone(),
                environment: environment.clone(),
                subagent_pool: subagent_pool.clone(),
                services,
                available: available_tools,
                added_dirs,
                questions,
                surfaces,
                idle: acp_background::idle_delivery(background_wait),
                report: starter_report,
                model_slot: Arc::clone(&model_slot),
            };
            let turns = acp_turns::open(opening, external, (opener, started), tools)?;
            return Ok(OpenedSession {
                engine: Engine::Acp(Box::new(turns)),
                config,
                global,
                environment,
                setup: SessionSetup {
                    system_prompt: None,
                    ..requested
                },
                owner: None,
                held_context: PromptContext::default(),
                browser: None,
                // Its agent's own process calls the model, so no runtime
                // waits on it: its turns lend and take back their slot
                // around the agent's requests to the served tools instead.
                model_slot,
            });
        }
        Err(rho) => *rho,
    };
    // The agent's own config, which may pin a model and reasoning, replaces
    // the loaded one.
    let config = agent.rho_config().cloned().unwrap_or(config);
    let SettledConfig {
        config,
        diagnostics,
    } = settle_bound_config(
        config,
        &agent,
        environment.credentials(),
        &ProviderRefreshStatus::NotAttempted,
        rho_providers::model::ReasoningRequestSource::PersistedOrDefault,
    )
    .await?;
    // Warming is for a model that ends its turn and sits idle on a process,
    // which only a session whose turns do not wait for one does. Decided as
    // the session opens: the setting's later changes stop or resume the
    // warming, not the offer.
    let cache_warming = match idle_turns {
        IdleTurns::Host if config.keep_cache_warm => CacheWarming::Host(Default::default()),
        IdleTurns::Host | IdleTurns::Never => CacheWarming::None,
    };
    // Bound before the tools are built, so the session's pull request inbox
    // is keyed by the id it opens with, and its processes' temp dir named
    // by it.
    let id = match &opening {
        Opening::New { .. } | Opening::Fork(_) => rho_sdk::SessionId::new(),
        Opening::Saved(stored) => rho_sdk::SessionId::from_string(stored.id())?,
    };
    if let Some(services) = services {
        let temp_dir = SessionTempDir::prepare(&session_temp_dir::temp_root(), &id)
            .inspect_err(|error| {
                tracing::warn!(
                    session = %id,
                    error = %format!("{error:#}"),
                    "could not make the session's temp dir; its processes keep the client's"
                )
            })
            .ok();
        environment.use_daemon_dirs(services.rho_home, temp_dir)?;
    }
    // Only a session whose idle turns the daemon starts links and watches
    // pull requests, since news could wake no other: one that waits as
    // `HostTurns`. A T3 Code session (`HostWakes`) has T3's own. A client
    // that takes no daemon turns (`rho run --detach`, ACP, `idle_wake:
    // never`) gets no tools, so its agent waits as a headless run does. A
    // session an agent of another runtime runs is gated by the same wait,
    // above (`acp_background::idle_delivery`). Likewise, only such a session
    // hears of the turns it starts in other sessions through session
    // control (see `peer_wake`).
    let (pull_requests, peer_sessions) = match background_wait {
        BackgroundWait::HostTurns => (
            services.map(|services| services.pull_requests.inbox(&id, cwd)),
            Some(PeerInbox::default()),
        ),
        BackgroundWait::HostWakes | BackgroundWait::HoldPrompt => (None, None),
    };
    // Every session the daemon runs may browse, whoever starts its turns:
    // the browser needs nothing to wake it.
    let browser =
        crate::browser::Browsers::session(services.and_then(|services| services.browsers), &id);
    let model_slot = Arc::new(ModelSlot::default());
    let build = SessionBuild {
        launch: SessionLaunch {
            config_path,
            left_out,
            diagnostics,
            agent,
            prompt_suffix: None,
            host_prompt,
        },
        host: HostCapabilities {
            session_secret_asks,
            questions,
            surfaces,
            pull_requests,
            browser: browser.clone(),
            peer_sessions,
            starter_report,
            children,
            idle_turns,
            subagent_pool,
            environment: environment.clone(),
            mcp_authorization: McpAuthorizationMode::NonInteractive,
            approvals: ApprovalPolicy::Host,
            parent_notices: None,
            session_use,
            // Opening never waits for a slow MCP server, as the in-process
            // TUI's first frame does not. A host's threads bind its task
            // tools when the session is built, so they need its MCP first.
            tool_sources: match children {
                ChildAgents::InProcess => ToolSourceLoad::Deferred,
                ChildAgents::HostThreads => ToolSourceLoad::Inline,
            },
            cache_warming,
            model_requests: Some(Arc::clone(&model_slot) as Arc<dyn rho_sdk::ModelRequestGate>),
        },
        run: RunShape {
            role: SessionRole::Daemon,
            max_steps: None,
            hook_labels: Default::default(),
        },
    };
    let session = SessionOpening {
        build,
        process_config: &config,
        host_mcp,
        cwd,
        added_dirs,
    };
    let owner = match &opening {
        Opening::Fork(parent) => Some(Owner::Forked(rho_sdk::SessionId::from_string(parent.id())?)),
        Opening::Saved(stored) => match stored.forked_from()? {
            Some(parent) => Some(Owner::Forked(rho_sdk::SessionId::from_string(&parent.id)?)),
            None => stored
                .subagent_parent()?
                .map(|parent| rho_sdk::SessionId::from_string(&parent.id).map(Owner::Delegated))
                .transpose()?,
        },
        Opening::New { .. } => None,
    };
    // Opening a session builds a large future; keep it on the heap.
    let runtime = match opening {
        Opening::New {
            started_by, model, ..
        } => {
            let model_settles = match model {
                // `new.rs` switches it to the model its client asked for,
                // which replaces one its agent names.
                Some(OpensOn::Asked(_)) => ModelSettles::AfterOpen,
                Some(_) | None => ModelSettles::AtOpen,
            };
            Box::pin(SessionRuntime::open_new(
                session,
                id,
                persistence,
                started_by,
                model_settles,
            ))
            .await?
        }
        Opening::Fork(parent) => {
            Box::pin(SessionRuntime::open_fork(session, id, &parent, persistence)).await?
        }
        Opening::Saved(stored) => {
            let mut runtime = Box::pin(SessionRuntime::open_saved(session, stored)).await?;
            debug_assert_eq!(
                runtime.session_id(),
                &id,
                "a saved session opens with its file's id"
            );
            if adds_to_saved {
                // The next turn would save it too; an unload before then
                // would lose it.
                if let Err(error) = runtime.save_state() {
                    tracing::warn!(
                        error = format!("{error:#}"),
                        "could not save the setup a reopen added; the session's next turn saves it"
                    );
                }
            }
            runtime
        }
    };
    Ok(OpenedSession {
        engine: Engine::Rho(Box::new(runtime)),
        config,
        global,
        environment,
        // Its file keeps the system prompt, which a later attach may have
        // replaced by the time a reopen reads this.
        setup: SessionSetup {
            system_prompt: None,
            ..requested
        },
        owner,
        held_context: PromptContext::default(),
        browser,
        model_slot,
    })
}

/// The root agent `stored` runs under, bound with `available_tools`: the
/// agent it was saved as, refused when that agent is gone, so a reopen never
/// runs a session as another agent (#1661), on the runtime that runs its
/// turns. It runs the agent's current
/// tools and model with the instructions the session was created
/// with (see [`agent_reopen::reopened`]). A session `/agent:` rebound binds
/// the root it was rebound from; the runtime then binds the child again
/// under that root's tools, with the child's own instructions. A runtime's
/// session agent runs its current definition, as it does a session a
/// handoff moved to its runtime.
fn bind_saved_agent(
    cwd: &Path,
    config: &Config,
    stored: &StoredSession,
    available_tools: AgentCapabilities,
    environment: &SessionEnvironment,
) -> anyhow::Result<BoundAgent> {
    // A handoff moved its turns to another runtime, whose agent runs them.
    if let Some((agent, runtime)) = stored
        .handed_off_agent()?
        .and_then(|runtime| Some((runtime.session_agent()?, runtime)))
    {
        let wanted = Wanted::Current(agent);
        return bind_agent(cwd, config, wanted, runtime, available_tools, environment);
    }
    let runtime = AgentRuntime::try_from(stored.runtime()?)
        .map_err(|_| anyhow::anyhow!("the session runs on a runtime this rho does not know"))?;
    let Some(root) = stored.root_agent()? else {
        // A delegated session written before launch identities were saved:
        // nothing names its root, so it runs under the default agent, as it
        // did then.
        return bind_agent(
            cwd,
            config,
            Wanted::Current(DEFAULT_AGENT_ID),
            runtime,
            available_tools,
            environment,
        );
    };
    let read = || stored.stored_system_prompt();
    let (agent, instructions) = match &root {
        SavedRoot::Own(agent) => (agent, Instructions::Rendered(&read)),
        SavedRoot::LaunchedFrom(agent) => (agent, Instructions::NotRendered),
    };
    // A runtime's session agent is rho's own, under an id no file takes:
    // its prompt and tools follow rho's releases, and the agent keeps its
    // conversation itself, so its sessions reopen on the current one.
    let wanted = match session_agent_runtime(&agent.id) {
        Some(_) => Wanted::Current(&agent.id),
        None => Wanted::Saved {
            agent,
            instructions,
        },
    };
    bind_agent(cwd, config, wanted, runtime, available_tools, environment)
}

/// The session agent of `runtime`, an agent's runtime, bound for a session
/// in `cwd` under `config`, as a session it runs reopens as it (see
/// [`bind_saved_agent`]): what a switch to `runtime` checks the session
/// against. Blocking.
pub(super) fn bind_session_agent(
    cwd: &Path,
    config: &Config,
    runtime: AgentRuntime,
    environment: &SessionEnvironment,
) -> anyhow::Result<ExternalAgent> {
    let id = runtime
        .session_agent()
        .ok_or_else(|| anyhow::anyhow!("rho's own loop runs no session agent"))?;
    bind_external(cwd, config, id, runtime, environment)
}

/// The agent `id` of `cwd`'s catalog, bound for a new session `runtime`, an
/// agent's runtime, runs in `cwd` under `config`. Blocking.
pub(super) fn bind_external(
    cwd: &Path,
    config: &Config,
    id: &str,
    runtime: AgentRuntime,
    environment: &SessionEnvironment,
) -> anyhow::Result<ExternalAgent> {
    let tools = root_host_tools(config, LaunchTools::All);
    bind_agent(
        cwd,
        config,
        Wanted::Current(id),
        runtime,
        tools,
        environment,
    )?
    .into_external()
    .map_err(|_| anyhow::anyhow!("{} runs on rho's own loop", runtime.display_name()))
}

/// Which definition of an agent a daemon session's root binds.
enum Wanted<'a> {
    /// The current definition of the agent with this id, as a new session
    /// binds.
    Current(&'a str),
    /// The agent a saved session reopens as, with whether its instructions
    /// are the session's.
    Saved {
        agent: &'a SavedAgent,
        instructions: Instructions<'a>,
    },
}

/// The `wanted` agent of `cwd`'s catalog as `environment`'s project trust
/// finds it, its model chosen among those `environment`'s credentials can
/// use, bound as the root of a daemon session on `runtime` with
/// `available_tools`.
fn bind_agent(
    cwd: &Path,
    config: &Config,
    wanted: Wanted<'_>,
    runtime: AgentRuntime,
    available_tools: AgentCapabilities,
    environment: &SessionEnvironment,
) -> anyhow::Result<BoundAgent> {
    let catalog = AgentCatalog::discover(cwd, environment.project_trust())?;
    let (entry, definition, age) = match wanted {
        Wanted::Current(id) => {
            let entry = catalog.find(id)?;
            (entry, entry.definition.clone(), SessionAge::New)
        }
        Wanted::Saved {
            agent,
            instructions,
        } => {
            let entry = catalog.find(&agent.id)?;
            (
                entry,
                agent_reopen::reopened(agent, &entry.definition, instructions)?,
                SessionAge::Saved,
            )
        }
    };
    let definition = Arc::new(definition);
    let mut bound = AgentBinder::bind_session(
        definition,
        (runtime, age),
        available_tools,
        config,
        environment.credentials().as_ref(),
    )?;
    bound.origin = (bound.definition() == &entry.definition).then_some(entry.metadata.origin);
    Ok(bound)
}

#[cfg(test)]
#[path = "open_tests.rs"]
mod tests;
