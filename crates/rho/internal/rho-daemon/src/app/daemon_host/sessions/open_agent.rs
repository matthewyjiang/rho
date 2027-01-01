//! Which agent a session opens with: a new one's, the one a saved session
//! was saved as, or a runtime's own.

use std::{path::Path, sync::Arc};

use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::{
    agent::{
        session_agent_runtime, AgentCapabilities, AgentCatalog, AgentDefinition, AgentOrigin,
        CannotRunOn, SessionAge, DEFAULT_AGENT_ID,
    },
    app::{
        agent_binding::{root_host_tools, AgentBinder, BoundAgent, ExternalAgent, LaunchTools},
        agent_reopen::{self, Instructions},
    },
    config::Config,
    session::{tree::HandoffAgent, SavedAgent, SavedRoot, Session as StoredSession},
    session_environment::SessionEnvironment,
};

/// The root agent `stored` runs under, bound with `available_tools`: the
/// agent it was saved as, refused when that agent is gone, so a reopen never
/// runs a session as another agent (#1661), on the runtime that runs its
/// turns. It runs the agent's current
/// tools and model with the instructions its conversation runs
/// on (see [`agent_reopen::reopened`]). A session `/agent:` rebound binds
/// the root it was rebound from; the runtime then binds the child again
/// under that root's tools, with the child's own instructions. A runtime's
/// session agent runs its current definition, as it does a session a
/// handoff moved to its runtime under it ([`HandoffAgent::Runtimes`]).
pub(super) fn bind_saved_agent(
    cwd: &Path,
    config: &Config,
    stored: &StoredSession,
    available_tools: AgentCapabilities,
    environment: &SessionEnvironment,
) -> anyhow::Result<BoundAgent> {
    // A handoff moved its turns to another runtime, whose own agent runs
    // them. One that kept the session's agent binds that below, or fails.
    if let Some((runtime, HandoffAgent::Runtimes)) = stored.handed_off_agent()? {
        if let Some(agent) = runtime.session_agent() {
            let wanted = Wanted::Current(agent);
            return bind_agent(cwd, config, wanted, runtime, available_tools, environment);
        }
    }
    let runtime = AgentRuntime::try_from(stored.runtime()?)
        .map_err(|_| anyhow::anyhow!("the session runs on a runtime this rho does not know"))?;
    bind_root(cwd, config, stored, runtime, available_tools, environment)
}

/// The agent that runs `stored`, a session of an agent of another runtime,
/// once it switches to rho's loop, bound as the reopen then binds it; or why
/// rho's loop can't run it, for people. Blocking.
pub(super) fn bind_returned_agent(
    cwd: &Path,
    config: &Config,
    stored: &StoredSession,
    environment: &SessionEnvironment,
) -> anyhow::Result<Result<BoundAgent, String>> {
    let tools = root_host_tools(config, LaunchTools::All);
    match bind_root(cwd, config, stored, AgentRuntime::Rho, tools, environment) {
        Ok(bound) => Ok(Ok(bound)),
        Err(error) => error.downcast::<CannotRunOn>().map(|refused| {
            Err(format!(
                "it can't run the session's agent '{}': {}",
                refused.agent, refused.why
            ))
        }),
    }
}

/// The agent `stored`'s file names as its root, on `runtime`, in the
/// session's instructions. The agent of a runtime's own that a session
/// opened as gives way to rho's plain one on rho's loop, as that one gives
/// way to it there ([`bind_switched_agent`]).
fn bind_root(
    cwd: &Path,
    config: &Config,
    stored: &StoredSession,
    runtime: AgentRuntime,
    available_tools: AgentCapabilities,
    environment: &SessionEnvironment,
) -> anyhow::Result<BoundAgent> {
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
        Some(_) if runtime == AgentRuntime::Rho => Wanted::Current(DEFAULT_AGENT_ID),
        Some(_) => Wanted::Current(&agent.id),
        None => Wanted::Saved {
            agent,
            instructions,
        },
    };
    bind_agent(cwd, config, wanted, runtime, available_tools, environment)
}

/// The agent that runs `stored`, a session of rho's loop, once it switches
/// to `runtime`, bound as the reopen then binds it (see
/// [`bind_saved_agent`]), and which one that is, for the handoff to record;
/// or why `runtime` can't run the session's, for people. The runtime's own
/// agent takes over only from one that adds nothing to rho
/// ([`AgentDefinition::is_plain`]), so no session loses its role or gains a
/// tool its agent doesn't list. Blocking.
pub(super) fn bind_switched_agent(
    cwd: &Path,
    config: &Config,
    stored: &StoredSession,
    runtime: AgentRuntime,
    environment: &SessionEnvironment,
) -> anyhow::Result<Result<(ExternalAgent, HandoffAgent), String>> {
    let to = runtime.display_name();
    // One it was saved as that is gone since, or that its file doesn't name.
    let unfound = |error: anyhow::Error| format!("could not find the session's agent: {error:#}");
    let root = match stored.root_agent() {
        Ok(root) => root,
        Err(error) => return Ok(Err(unfound(error))),
    };
    let Some(SavedRoot::Own(saved)) = root else {
        return Ok(Err(format!(
            "the session runs as an agent `/agent:` started, which only rho runs; start a new session on {to} instead"
        )));
    };
    // One that opened as a runtime's own agent and went back to rho's loop
    // since runs as rho's plain one ([`bind_root`]).
    if session_agent_runtime(&saved.id).is_some() {
        let agent = bind_session_agent(cwd, config, runtime, environment)?;
        return Ok(Ok((agent, HandoffAgent::Runtimes)));
    }
    let read = || stored.stored_system_prompt();
    let wanted = Wanted::Saved {
        agent: &saved,
        instructions: Instructions::Rendered(&read),
    };
    let found = match FoundAgent::find(cwd, wanted, environment) {
        Ok(found) => found,
        Err(error) => return Ok(Err(unfound(error))),
    };
    if found.definition.is_plain() {
        let agent = bind_session_agent(cwd, config, runtime, environment)?;
        return Ok(Ok((agent, HandoffAgent::Runtimes)));
    }
    let tools = root_host_tools(config, LaunchTools::All);
    match found.bind(config, runtime, tools, environment) {
        Ok(bound) => Ok(Ok((external(bound, runtime)?, HandoffAgent::Sessions))),
        Err(error) => error.downcast::<CannotRunOn>().map(|refused| {
            Err(format!(
                "it can't run the session's agent '{}': {}; start a new session on {to} instead",
                refused.agent, refused.why
            ))
        }),
    }
}

/// The session agent of `runtime`, an agent's runtime, bound for a session
/// in `cwd` under `config`. Blocking.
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
    let wanted = Wanted::Current(id);
    external(
        bind_agent(cwd, config, wanted, runtime, tools, environment)?,
        runtime,
    )
}

/// `bound`, which `runtime`, an agent's runtime, runs.
fn external(bound: BoundAgent, runtime: AgentRuntime) -> anyhow::Result<ExternalAgent> {
    bound
        .into_external()
        .map_err(|_| anyhow::anyhow!("{} runs on rho's own loop", runtime.display_name()))
}

/// Which definition of an agent a daemon session's root binds.
pub(super) enum Wanted<'a> {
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
pub(super) fn bind_agent(
    cwd: &Path,
    config: &Config,
    wanted: Wanted<'_>,
    runtime: AgentRuntime,
    available_tools: AgentCapabilities,
    environment: &SessionEnvironment,
) -> anyhow::Result<BoundAgent> {
    FoundAgent::find(cwd, wanted, environment)?.bind(config, runtime, available_tools, environment)
}

/// A [`Wanted`] agent as its catalog has it.
struct FoundAgent {
    definition: AgentDefinition,
    age: SessionAge,
    origin: AgentOrigin,
}

impl FoundAgent {
    fn find(
        cwd: &Path,
        wanted: Wanted<'_>,
        environment: &SessionEnvironment,
    ) -> anyhow::Result<Self> {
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
        Ok(Self {
            definition,
            age,
            origin: entry.metadata.origin,
        })
    }

    fn bind(
        self,
        config: &Config,
        runtime: AgentRuntime,
        available_tools: AgentCapabilities,
        environment: &SessionEnvironment,
    ) -> anyhow::Result<BoundAgent> {
        let mut bound = AgentBinder::bind_session(
            Arc::new(self.definition),
            (runtime, self.age),
            available_tools,
            config,
            environment.credentials().as_ref(),
        )?;
        bound.origin = Some(self.origin);
        Ok(bound)
    }
}
