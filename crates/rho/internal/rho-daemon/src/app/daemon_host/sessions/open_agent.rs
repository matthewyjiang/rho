//! Which agent a session opens with: a new one's, the one a saved session
//! was saved as, or a runtime's own.

use std::{path::Path, sync::Arc};

use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::{
    agent::{session_agent_runtime, AgentCapabilities, AgentCatalog, SessionAge, DEFAULT_AGENT_ID},
    app::{
        agent_binding::{root_host_tools, AgentBinder, BoundAgent, ExternalAgent, LaunchTools},
        agent_reopen::{self, Instructions},
    },
    config::Config,
    session::{SavedAgent, SavedRoot, Session as StoredSession},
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
/// handoff moved to its runtime.
pub(super) fn bind_saved_agent(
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
    bound.origin = Some(entry.metadata.origin);
    Ok(bound)
}
