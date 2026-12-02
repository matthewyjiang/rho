use pretty_assertions::assert_eq;

use super::{served_capabilities, SERVED};
use crate::{
    agent::{AgentCapabilities, ToolCapability},
    app::session_runtime::QuestionSupport,
};

// Covers: a Claude definition's `tools:` bound what rho serves its agent:
// a bare `Bash` brings the tools that run commands or start agents and
// sessions, a bare `WebFetch` the one that reads stored web content, and
// both together the web fetch that also reads GitHub signed in; a scoped
// `Bash(git *)` brings none of them; a client that shows no questions
// gets no questionnaire; the rest are served either way.
// Owner: daemon sessions on an external runtime (served tools' grant).
#[test]
fn a_definitions_tools_bound_what_its_agent_is_served() {
    use ToolCapability::*;

    let available = AgentCapabilities::new(
        SERVED
            .into_iter()
            .map(|(capability, _)| capability)
            .collect(),
    );
    let always = [Questionnaire, Rho, Skill, PullRequests];
    let commands = [Process, Agent, Agents, Sessions, Workflow, Browser];
    let shown = QuestionSupport::Available;
    let cases: [(&[&str], QuestionSupport, Vec<ToolCapability>); 6] = [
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
            QuestionSupport::Unavailable,
            vec![Rho, Skill, PullRequests],
        ),
    ];
    for (tools, questions, expected) in cases {
        let tools: Vec<String> = tools.iter().map(|tool| (*tool).to_owned()).collect();

        assert_eq!(
            served_capabilities(&available, questions, &tools),
            AgentCapabilities::new(expected.into_iter().collect()),
            "{tools:?} {questions:?}"
        );
    }
}
