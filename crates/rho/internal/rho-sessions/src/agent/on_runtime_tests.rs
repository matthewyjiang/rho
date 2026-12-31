use std::path::Path;

use pretty_assertions::assert_eq;

use super::*;
use crate::agent::{parse_definition, AgentCatalog};
use rho_other_agents::agent_runtime::AgentRuntime;

/// The definition of agent `id`, whose file's front matter holds `fields`
/// besides its description, and whose instructions are `body`.
fn agent(id: &str, fields: &str, body: &str) -> AgentDefinition {
    let file = format!("---\ndescription: test\n{fields}---\n{body}");
    parse_definition(Path::new("agent.md"), id, &file).unwrap()
}

/// What Claude Code runs `definition` with: Claude's tools, never its
/// subagents, and its reasoning level; or why it can't.
fn on_claude(
    definition: &AgentDefinition,
    entries: &BTreeMap<String, InternalAgentModelConfig>,
) -> Result<(String, Option<ReasoningLevel>), String> {
    match on_runtime(
        definition,
        AgentRuntime::ClaudeCli,
        entries,
        SessionAge::New,
    ) {
        Ok(OnRuntime::StandIn(StandIn {
            runtime: AgentRuntimeSpec::ClaudeCli(config),
            ..
        })) => {
            assert_eq!((config.model, config.inherit_claude_config), (None, false));
            let tools = match config.tools {
                ClaudeToolPolicy::None => String::new(),
                ClaudeToolPolicy::Allow(tools) => tools.join(" "),
            };
            Ok((tools, config.reasoning))
        }
        Ok(OnRuntime::AsDefined) => Ok(("its own".to_owned(), None)),
        Ok(other) => panic!("not on Claude Code: {other:?}"),
        Err(refused) => Err(refused.to_string()),
    }
}

// Covers: which agents Claude Code runs, each with Claude's tools in place
// of those it lists that have one, and why it refuses each other one.
// Owner: an agent's runtimes (on_runtime).
#[test]
fn claude_code_runs_the_agents_that_add_to_its_prompt() {
    let none = BTreeMap::new();
    let own_model: BTreeMap<_, _> = [(
        "mine".to_owned(),
        InternalAgentModelConfig::new("openai".into(), "gpt-5.5".into(), "api-key".into()),
    )]
    .into();
    let builtin = |id| builtin_definition(id).unwrap();
    let mine = |fields| agent("mine", fields, "Do it.");
    let every = "Bash Edit Glob Grep Read TodoWrite WebFetch WebSearch Write";
    let runs = |tools: &str, reasoning| Ok((tools.to_owned(), reasoning));
    let refuses = |id: &str, why: &str| Err(format!("could not open '{id}' on Claude Code: {why}"));
    let high = Some(ReasoningLevel::High);

    let cases = [
        (
            "lead",
            builtin("lead"),
            &none,
            runs(every, /*reasoning*/ high),
        ),
        (
            "served tools alone",
            mine("tools: [questionnaire, rho, skill, ui, pull_requests]\n"),
            &none,
            runs("", /*reasoning*/ None),
        ),
        (
            "served tools within a shell's reach",
            mine("tools: [shell, sessions, process, browser, workflow, agents]\n"),
            &none,
            runs("Bash", /*reasoning*/ None),
        ),
        (
            "served tools beyond its reach",
            mine("tools: [read_file, sessions, get_search_content, rho]\n"),
            &none,
            runs("Read", /*reasoning*/ None),
        ),
        (
            "subagents",
            mine("tools: [agent, list_dir, bash]\n"),
            &none,
            runs("Bash Glob", /*reasoning*/ None),
        ),
        (
            "every tool",
            mine(""),
            &none,
            runs(
                "Read Glob Grep Edit Write Bash WebSearch WebFetch TodoWrite",
                /*reasoning*/ None,
            ),
        ),
        (
            "Claude Code's own",
            builtin("claude-cli"),
            &none,
            runs("its own", /*reasoning*/ None),
        ),
        (
            "no instructions",
            builtin("default"),
            &none,
            refuses("default", "it has no instructions of its own"),
        ),
        (
            "a prompt in place of rho's",
            mine("prompt: replace\n"),
            &none,
            refuses("mine", "it replaces rho's prompt instead of adding to it"),
        ),
        (
            "a model in its file",
            mine("model: gpt-5.5\n"),
            &none,
            refuses("mine", "it names a model of its own"),
        ),
        (
            "a model in the config",
            mine(""),
            &own_model,
            refuses("mine", "it names a model of its own"),
        ),
        (
            "a level Claude lacks",
            mine("reasoning: minimal\n"),
            &none,
            refuses(
                "mine",
                "its reasoning level 'minimal' has no counterpart there",
            ),
        ),
        (
            "tools nothing stands in for",
            mine("tools: [read_file, powershell, advisor]\n"),
            &none,
            runs("Read", /*reasoning*/ None),
        ),
        (
            "another runtime's",
            builtin("antigravity"),
            &none,
            refuses("antigravity", "it is an agent of Antigravity's"),
        ),
    ];

    for (name, definition, entries, expected) in cases {
        assert_eq!(on_claude(&definition, entries), expected, "{name}");
    }
}

// Covers: `shell` in the tools an agent of rho's lists is served as this
// platform's own shell, as rho's loop binds it. Kills: the listed name
// matched as is, which serves the agent's scripts no shell.
// Owner: an agent's runtimes (served tools' names).
#[test]
fn a_listed_shell_is_served_as_the_platforms_own() {
    let listed = RhoTools::Listed(ToolPolicy::Allow([ToolCapability::Shell].into()));
    let own = match cfg!(windows) {
        true => ToolCapability::Powershell,
        false => ToolCapability::Bash,
    };
    assert_eq!(
        listed.of(AgentCapabilities::all_host_tools()),
        AgentCapabilities::new([own].into())
    );
}

// Covers: an agent of rho's on Antigravity is told to use agy's tools only
// where its mode keeps them, and that it goes without the others. Kills: a
// reviewer in Plan sent to `run_command`, which agy doesn't have there.
// Owner: an agent's runtimes (served tools' names).
#[test]
fn a_plan_agent_is_named_only_the_tools_antigravity_keeps() {
    let listed = RhoTools::Listed(ToolPolicy::Allow(BTreeSet::from([
        ToolCapability::ReadFile,
        ToolCapability::Shell,
        ToolCapability::Grep,
    ])));
    let served = AgentCapabilities::new(BTreeSet::from([ToolCapability::Grep]));
    let told = |mode| {
        let own = listed.own_names(AgentRuntime::Antigravity, mode).unwrap();
        (
            own.into_values().collect::<Vec<_>>(),
            listed.left_out(AgentRuntime::Antigravity, mode, &served),
        )
    };

    assert_eq!(
        [PermissionMode::Plan, PermissionMode::Bypass].map(told),
        [
            (vec!["read_file"], vec!["shell".to_owned()]),
            (vec!["read_file", "run_command"], vec![]),
        ]
    );
}

// Covers: a session on Claude Code reopens after its agent was given a
// model, or a reasoning level Claude lacks, taking neither.
// Owner: an agent's runtimes (on_runtime).
#[test]
fn a_saved_session_reopens_whatever_model_its_agent_was_given_since() {
    let changed = agent("mine", "model: gpt-5.5\nreasoning: minimal\n", "Do it.");
    let reopened = on_runtime(
        &changed,
        AgentRuntime::ClaudeCli,
        &BTreeMap::new(),
        SessionAge::Saved,
    );
    let Ok(OnRuntime::StandIn(StandIn {
        runtime: AgentRuntimeSpec::ClaudeCli(config),
        ..
    })) = reopened
    else {
        panic!("the session reopens, got {reopened:?}");
    };
    assert_eq!((config.model, config.reasoning), (None, None));
}

// Covers: the runtimes a client is offered for an agent are those a session
// opens it on: rho's loop and Claude Code for the agents that lead work and
// those they start, rho's alone for one Claude Code refuses, its own for a
// runtime's agent, and none for one no session runs.
// Owner: an agent's runtimes (on_runtime).
#[test]
fn a_client_is_offered_the_runtimes_a_session_opens_an_agent_on() {
    let home = tempfile::tempdir().unwrap();
    let agents = home.path().join(".rho/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("mine.md"),
        "---\ndescription: test\nruntime: claude-cli\n---\nDo it.",
    )
    .unwrap();
    let catalog = AgentCatalog::discover_with_home(home.path(), Some(home.path())).unwrap();
    let offered = |id: &str| {
        let entry = catalog
            .iter_with_internal()
            .find(|entry| entry.definition.id.as_str() == id)
            .unwrap_or_else(|| panic!("no agent '{id}'"));
        session_runtimes(entry, &BTreeMap::new())
    };
    let both = vec![AgentRuntime::Rho, AgentRuntime::ClaudeCli];

    assert_eq!(
        [
            "lead",
            "orchestrator",
            "pr-worker",
            "default",
            "devin",
            "mine",
            "advisor"
        ]
        .map(offered),
        [
            both.clone(),
            both.clone(),
            both,
            vec![AgentRuntime::Rho],
            vec![AgentRuntime::Devin],
            vec![],
            vec![],
        ]
    );
}
