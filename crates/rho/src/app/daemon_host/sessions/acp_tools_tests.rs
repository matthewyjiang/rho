use std::sync::Arc;

use pretty_assertions::assert_eq;

use super::{listed, served_capabilities, SurfaceSupport, CLAUDE_MCP_DESCRIPTION_LIMIT, SERVED};
use crate::{
    agent::{AgentCapabilities, ToolCapability},
    app::{
        pull_requests::{PullRequests, ScriptedForge},
        session_runtime::QuestionSupport,
        subagent_pool::SubagentPool,
        workflow_cli::workflow_tool_service,
    },
    browser::Browsers,
    config::Config,
    diagnostics::RuntimeDiagnostics,
    tools::{
        sdk_registry::{AppToolSet, DelegationConfig, ToolCaller, ToolSetOptions},
        ui::SurfaceHost,
        workflow_tracker::WorkflowRunTracker,
    },
};

/// Every capability rho may serve an agent.
fn every_served() -> AgentCapabilities {
    AgentCapabilities::new(
        SERVED
            .into_iter()
            .map(|(capability, _)| capability)
            .collect(),
    )
}

// Covers: a Claude definition's `tools:` bound what rho serves its agent:
// a bare `Bash` brings the tools that run commands or start agents and
// sessions, a bare `WebFetch` the one that reads stored web content, and
// both together the web fetch that also reads GitHub signed in; a scoped
// `Bash(git *)` brings none of them; clients that show no questions get
// no questionnaire, and clients that draw no surfaces no `ui`; the rest
// are served either way.
// Owner: daemon sessions on an external runtime (served tools' grant).
#[test]
fn a_definitions_tools_bound_what_its_agent_is_served() {
    use ToolCapability::*;

    let available = every_served();
    let always = [Questionnaire, Ui, Rho, Skill, PullRequests];
    let commands = [Process, Agent, Agents, Sessions, Workflow, Browser];
    let shown = (QuestionSupport::Available, SurfaceSupport::Available);
    let cases: [(&[&str], _, Vec<ToolCapability>); 7] = [
        (
            &["Bash", "WebFetch"],
            shown,
            [&always[..], &commands, &[GetSearchContent, FetchContent]].concat(),
        ),
        (
            &["Read", "Bash", "Edit"],
            shown,
            [&always[..], &commands].concat(),
        ),
        (&["Bash(git *)"], shown, always.to_vec()),
        (
            &["WebFetch"],
            shown,
            [&always[..], &[GetSearchContent]].concat(),
        ),
        (&["Read"], shown, always.to_vec()),
        (
            &["Read"],
            (QuestionSupport::Unavailable, SurfaceSupport::Available),
            vec![Ui, Rho, Skill, PullRequests],
        ),
        (
            &["Read"],
            (QuestionSupport::Available, SurfaceSupport::Unavailable),
            vec![Questionnaire, Rho, Skill, PullRequests],
        ),
    ];
    for (tools, (questions, surfaces), expected) in cases {
        let tools: Vec<String> = tools.iter().map(|tool| (*tool).to_owned()).collect();

        assert_eq!(
            served_capabilities(&available, questions, surfaces, &tools),
            AgentCapabilities::new(expected.into_iter().collect()),
            "{tools:?} {questions:?} {surfaces:?}"
        );
    }
}

// Covers: every tool rho serves an agent, as listed to it, fits the
// description Claude Code keeps whole, so none reaches the agent cut short:
// `ui`'s Express notation, some 15,000 characters, goes in the agent's
// instructions instead.
// Owner: daemon sessions on an external runtime (served tools' listing).
#[test]
fn every_served_tool_fits_the_description_claude_code_keeps() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let session = rho_sdk::SessionId::new();
    let capabilities = served_capabilities(
        &every_served(),
        QuestionSupport::Available,
        SurfaceSupport::Available,
        &["Bash".to_owned(), "WebFetch".to_owned()],
    );
    let pull_requests = PullRequests::open(root.path(), Arc::new(ScriptedForge::default()));
    let tracker = WorkflowRunTracker::new();
    let options = ToolSetOptions::new(capabilities)
        .caller(ToolCaller::ExternalAgent)
        .surfaces(Some(SurfaceHost::default()))
        .pull_requests(Some(pull_requests.inbox(&session, root.path())))
        // A daemon's browser, which starts nothing until a tool runs.
        .browser(Browsers::session(
            Browsers::for_daemon(
                root.path(),
                Box::new(|| Box::pin(async { Default::default() })),
            )
            .as_ref(),
            &session,
        ))
        .workflow_tracker(tracker.clone())
        // The built-in agents alone, not the ones this machine's user
        // defined, which the `agent` tool's description lists too.
        .delegation(DelegationConfig::new(
            root.path().to_owned(),
            root.path().join("config.toml"),
            Some(Arc::new(
                crate::agent::AgentCatalog::from_sources(Default::default()).unwrap(),
            )),
            SubagentPool::Own,
        ))
        .workflow(workflow_tool_service(
            root.path().to_owned(),
            Some(root.path().join("config.toml")),
            tracker,
            SubagentPool::Own,
            Default::default(),
        ));
    let set = AppToolSet::new(&config, RuntimeDiagnostics::new(&config), options);

    let too_long: Vec<(String, usize)> = set
        .tools()
        .iter()
        .map(listed)
        .map(|tool| {
            let chars = tool
                .description
                .as_deref()
                .unwrap_or_default()
                .chars()
                .count();
            (tool.name.to_string(), chars)
        })
        .filter(|(_, chars)| *chars > CLAUDE_MCP_DESCRIPTION_LIMIT)
        .collect();

    assert!(
        set.tools().iter().any(|tool| tool.spec().name == "ui"),
        "the served set lists `ui`"
    );
    assert_eq!(
        too_long,
        Vec::new(),
        "served tools (name, description characters) over Claude Code's \
         {CLAUDE_MCP_DESCRIPTION_LIMIT}-character description limit"
    );
}
