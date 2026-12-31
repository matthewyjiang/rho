//! The tools a session serves an agent of another runtime, for tests.

use std::{path::Path, sync::Arc};

use rho_other_agents::agent_runtime::AgentRuntime;
use rho_pull_requests::PullRequestInbox;

use super::{inbox_for, listed, scripts_only, served_capabilities, served_within, Reach};
use crate::{
    agent::AgentCapabilities,
    app::{
        background_delivery::BackgroundSources, session_runtime::QuestionSupport,
        session_workflows::tool_service::workflow_tool_service, subagent_manager::SubagentManager,
        subagent_pool::SubagentPool,
    },
    browser::Browsers,
    config::Config,
    diagnostics::RuntimeDiagnostics,
    tools::{
        sdk_registry::{
            test_host, AppToolSet, DelegationConfig, IdleDelivery, SessionHost, ToolCaller,
            ToolSetOptions,
        },
        ui::SurfaceHost,
        workflow_tracker::{WorkflowFinishedSnapshot, WorkflowRunTracker},
    },
};

/// Every capability rho may serve an agent on `runtime`.
pub(super) fn every_served(runtime: AgentRuntime) -> AgentCapabilities {
    AgentCapabilities::new(served_within(runtime, &[Reach::Commands, Reach::WebReads]).collect())
}

/// The tools a session serves an agent on `runtime` granted `Bash` and `WebFetch`, on
/// clients that show questions and draw surfaces, woken as `idle` says,
/// with the built-in agents alone.
pub fn served_set(
    host: SessionHost,
    root: &Path,
    runtime: AgentRuntime,
    idle: IdleDelivery,
    inbox: PullRequestInbox,
) -> AppToolSet {
    let config = Config::default();
    let session = rho_sdk::SessionId::new();
    let capabilities = served_capabilities(
        runtime,
        &every_served(runtime),
        QuestionSupport::Available,
        &[Reach::Commands, Reach::WebReads],
    );
    let tracker = WorkflowRunTracker::new();
    let options = ToolSetOptions::new(capabilities)
        .scripts_only(scripts_only(runtime))
        .caller(ToolCaller::ExternalAgent(idle))
        .surfaces(Some(SurfaceHost::default()))
        .pull_requests(Some(inbox_for(idle, inbox)))
        // A daemon's browser, which starts nothing until a tool runs.
        .browser(Browsers::session(
            Browsers::for_daemon(root, Box::new(|| Box::pin(async { Default::default() })))
                .as_ref(),
            &session,
        ))
        .workflow_tracker(tracker.clone())
        // The built-in agents alone, not the ones this machine's user
        // defined, which the `agent` tool's description lists too.
        .delegation(DelegationConfig::new(
            root.to_owned(),
            root.join("config.toml"),
            Some(Arc::new(
                crate::agent::AgentCatalog::from_sources(Default::default()).unwrap(),
            )),
            SubagentPool::Own,
        ))
        .workflow(workflow_tool_service(
            host,
            root.to_owned(),
            Some(root.join("config.toml")),
            tracker,
            SubagentPool::Own,
            Default::default(),
        ));
    AppToolSet::new(
        host,
        &config,
        RuntimeDiagnostics::new(&config, host.ledger),
        options,
    )
}

/// The name of each tool of `set`, with the characters of its description as
/// it is listed to the agent.
pub fn description_chars(set: &AppToolSet) -> Vec<(String, usize)> {
    set.tools()
        .iter()
        .map(listed)
        .map(|tool| {
            let description = tool.description.as_deref().unwrap_or_default();
            (tool.name.to_string(), description.chars().count())
        })
        .collect()
}

/// The subagents of a session in `root`.
pub fn manager(root: &Path) -> SubagentManager {
    SubagentManager::new(
        test_host(),
        Config::default(),
        root.join("config.toml"),
        root.to_path_buf(),
        SubagentPool::Own,
    )
}

/// What a session delivers of its subagents and workflows alone.
pub fn sources<'a>(
    manager: &'a SubagentManager,
    workflows: &'a WorkflowRunTracker,
) -> BackgroundSources<'a> {
    BackgroundSources {
        subagents: Some(manager),
        processes: None,
        workflows,
        surfaces: None,
        pull_requests: None,
        triggers: None,
        lost_work: None,
        peer_sessions: None,
        answers: None,
    }
}

/// Registers workflow run `run` to `session`, finished when `finished`.
pub fn workflow(workflows: &WorkflowRunTracker, session: &str, run: &str, finished: bool) {
    assert!(workflows.register_start(run, "fixture", "digest", Some(session.into())));
    if finished {
        workflows.mark_finished(
            run,
            WorkflowFinishedSnapshot {
                lifecycle: "completed".into(),
                outcome: Some(rho_workflow::WorkflowOutcome::Success),
                nodes: Vec::new(),
                error: None,
                outputs: Vec::new(),
            },
        );
    }
}
