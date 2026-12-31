use std::sync::Arc;

use pretty_assertions::assert_eq;

use super::{
    antigravity_reach, claude_reach, delivery,
    fixture::{self, every_served},
    served_capabilities, AgentRuntime, McpClient,
};
use crate::{
    agent::{AgentCapabilities, RhoTools, ToolCapability},
    app::{peer_sessions::PeerInbox, session_runtime::QuestionSupport},
    tools::{
        sdk_registry::{test_host, AppToolSet, IdleDelivery},
        ui::{notation, notation_part},
    },
};
use rho_pull_requests::{PullRequests, ScriptedForge};

/// What rho serves the agent of a definition of `runtime`'s that lists
/// `tools`, on clients that show `questions` or not.
fn served(runtime: AgentRuntime, tools: &[&str], questions: QuestionSupport) -> AgentCapabilities {
    let reach = match runtime {
        AgentRuntime::Antigravity => {
            let tools: Vec<_> = tools.iter().map(|tool| tool.parse().unwrap()).collect();
            antigravity_reach(&tools)
        }
        _ => claude_reach(&tools.iter().map(ToString::to_string).collect::<Vec<_>>()),
    };
    let file_reads = RhoTools::Every.file_reads(runtime, tools.iter().copied());
    let every = every_served(runtime);
    served_capabilities(runtime, &every, questions, (&reach, &file_reads))
}

// Covers: a definition's `tools:` bound what rho serves its agent: a bare
// `Bash`, or agy's `run_command`, brings the tools that run commands or
// start agents and sessions, and rho's file and shell tools, a bare `WebFetch`, or agy's `search_web`, the
// one that reads stored web content, and both together the web fetch that
// also reads GitHub signed in; a scoped `Bash(git *)` brings
// none of them; a tool that only reads files brings rho's that do the same,
// and no other; clients that show no questions get no
// questionnaire; the rest are served either way, agy's checklist too.
// Owner: daemon sessions on an external runtime (served tools' grant).
#[test]
fn a_definitions_tools_bound_what_its_agent_is_served() {
    use ToolCapability::*;

    let always = [Questionnaire, Ui, Rho, Skill, PullRequests, Triggers];
    let commands = [
        Process, Agent, Agents, Sessions, Workflow, Browser, ReadFile, Glob, Grep, ListDir, Edit,
        WriteFile, Bash, Powershell,
    ];
    let (claude, agy) = (AgentRuntime::ClaudeCli, AgentRuntime::Antigravity);
    let web = [GetSearchContent, FetchContent];
    let cases: [(_, &[&str], Vec<ToolCapability>); 11] = [
        (
            claude,
            &["Bash", "WebFetch"],
            [&commands[..], &web].concat(),
        ),
        (claude, &["Read", "Bash", "Edit"], commands.to_vec()),
        (claude, &["Bash(git *)"], vec![]),
        (claude, &["WebFetch"], vec![GetSearchContent]),
        (claude, &["Read"], vec![ReadFile]),
        (claude, &["Read(src/**)", "Edit"], vec![]),
        (claude, &["Glob", "Grep"], vec![Glob, ListDir, Grep]),
        (
            agy,
            &["read_file", "run_command", "search_web"],
            [&commands[..], &web].concat(),
        ),
        (agy, &["run_command"], commands.to_vec()),
        (agy, &["search_web"], vec![GetSearchContent]),
        (agy, &["read_file", "edit_file"], vec![ReadFile]),
    ];
    for (runtime, tools, mut expected) in cases {
        expected.extend(always.clone());
        if runtime == agy {
            expected.push(Todo);
        }
        let mut expected = AgentCapabilities::new(expected.into_iter().collect());
        assert_eq!(
            served(runtime, tools, QuestionSupport::Available),
            expected,
            "{tools:?}"
        );
        expected.remove(&Questionnaire);
        assert_eq!(
            served(runtime, tools, QuestionSupport::Unavailable),
            expected,
            "{tools:?}, no questions"
        );
    }
}

/// [`fixture::served_set`] on the test host.
fn served_set(root: &std::path::Path, runtime: AgentRuntime, idle: IdleDelivery) -> AppToolSet {
    let inbox = PullRequests::open(root, Arc::new(ScriptedForge::default()))
        .inbox(&rho_sdk::SessionId::new(), root);
    fixture::served_set(test_host(), root, runtime, idle, inbox)
}

// Covers: the tools each runtime's agent is declared are few, one per job:
// rho's file and shell tools are left to scripts everywhere, as are the
// rarely used ones, and rho's page reader and checklist are declared to agy
// alone, which has none of its own. Declared tools cost every session
// context, so a new one here is a choice.
// Owner: daemon sessions on an external runtime (served tools' listing).
#[test]
fn each_runtime_is_declared_one_tool_per_job() {
    let shared = [
        "agent",
        "agents",
        "codemode",
        "process",
        "questionnaire",
        "sessions",
        "skill",
        "tool_search",
        "ui",
        "unwatch_pull_request",
        "watch_pull_request",
    ];
    for (runtime, own) in [
        (AgentRuntime::ClaudeCli, &[][..]),
        (AgentRuntime::Kiro, &[]),
        (AgentRuntime::Antigravity, &["fetch_content", "todo"]),
    ] {
        let root = tempfile::tempdir().unwrap();
        let set = served_set(root.path(), runtime, IdleDelivery::WakeTurn);
        let mut declared: Vec<String> =
            set.declared().iter().map(|tool| tool.spec().name).collect();
        declared.sort();
        let mut expected = [&shared[..], own].concat();
        expected.sort_unstable();
        assert_eq!(declared, expected, "{runtime:?}");
    }
}

// Covers: the Express notation reaches the agent of every runtime whole:
// each result a `ui` call returns it in fits what the runtime keeps, the
// line that names the next part included, and the parts make the whole.
// Owner: daemon sessions on an external runtime (served tools' results).
#[test]
fn the_ui_notation_fits_the_results_each_runtime_keeps() {
    for (client, count) in [
        (McpClient::ClaudeCode, 1),
        (McpClient::Antigravity, 2),
        (McpClient::Kiro, 1),
    ] {
        let limit = client.result_limit();
        let text = notation(Default::default());
        let parts: Vec<String> = (1..)
            .map_while(|part| notation_part(&text, Some(limit), part).ok())
            .collect();
        let mut rest = text.as_str();
        for (index, part) in parts.iter().enumerate() {
            let text = match index + 1 == parts.len() {
                true => part.as_str(),
                false => part.rsplit_once("\n[Part ").expect("it names the next").0,
            };
            rest = rest.strip_prefix(text).expect("the parts are in order");
        }

        assert_eq!(
            (
                parts.len(),
                parts.iter().all(|part| part.len() <= limit),
                rest,
            ),
            (count, true, ""),
            "{client:?}"
        );
    }
}

// Covers: `watch_pull_request` is served only to an agent whose session the
// daemon wakes, whose news a turn the daemon starts delivers; the pull
// request links, and the end of an earlier watch, are served either way.
// Kills: the watch served where nothing would deliver its news (the agent
// waits on news that never comes while idle), or withheld where a wake
// would deliver it.
// Owner: daemon sessions on an external runtime (served tools' wake gate).
#[test]
fn watch_pull_request_is_served_only_where_the_daemon_wakes_the_session() {
    let links = [
        "link_pull_request",
        "list_session_pull_requests",
        "unlink_pull_request",
        "unwatch_pull_request",
    ];
    let mut seen = Vec::new();
    for idle in [IdleDelivery::WakeTurn, IdleDelivery::NextPrompt] {
        let root = tempfile::tempdir().unwrap();
        let set = served_set(root.path(), AgentRuntime::Antigravity, idle);
        let mut pull_request_tools: Vec<String> = set
            .tools()
            .iter()
            .map(|tool| tool.spec().name)
            .filter(|name| name.contains("pull_request"))
            .collect();
        pull_request_tools.sort();
        seen.push((idle, pull_request_tools));
    }

    let names = |names: &[&str]| -> Vec<String> {
        let mut names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        names.sort();
        names
    };
    assert_eq!(
        seen,
        vec![
            (
                IdleDelivery::WakeTurn,
                names(&[&links[..], &["watch_pull_request"]].concat())
            ),
            (IdleDelivery::NextPrompt, names(&links)),
        ]
    );
}

// Covers: the background work a served session delivers takes the news of
// its watched pull requests and the notices of the turns it starts in
// other sessions only where the daemon wakes it, though its tools hold the
// pull request inbox either way (for the link tools). Kills: pull request
// news kept for a session nothing wakes (it would wait on news only a wake
// delivers), and the peer inbox dropped from a woken session (a turn it
// started ends unheard).
// Owner: daemon ACP background delivery (sources per wake).
#[test]
fn only_a_woken_session_delivers_pull_request_news_and_peer_notices() {
    let mut seen = Vec::new();
    for idle in [IdleDelivery::WakeTurn, IdleDelivery::NextPrompt] {
        let root = tempfile::tempdir().unwrap();
        let set = served_set(root.path(), AgentRuntime::Antigravity, idle);
        let peers = PeerInbox::default();
        let sources = delivery::sources_of(&set, idle, Some(&peers));
        seen.push((
            idle,
            set.pull_requests().is_some(),
            sources.pull_requests.is_some(),
            sources.peer_sessions.is_some(),
        ));
    }

    // (woken, the tools hold the inbox, delivers pull request news, delivers
    // peer notices)
    assert_eq!(
        seen,
        vec![
            (IdleDelivery::WakeTurn, true, true, true),
            (IdleDelivery::NextPrompt, true, false, false),
        ]
    );
}
