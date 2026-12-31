//! The subagents a session on Claude Code starts with rho's `agent` tool.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, SessionNewQueried},
    JobListParams, JobState, JobSummary, ModelRef, SetupModel,
};
use serde_json::{json, Value};

use super::{call, dirs, end, list_tools, Stage};
use crate::{
    acp_sessions::{journaled, on_claude_code, Part},
    sessions::settled,
};

/// Whether `job` is of a run of agent `id`.
fn runs(job: &JobSummary, id: &str) -> bool {
    job.child.as_ref().and_then(|child| child.agent.as_deref()) == Some(id)
}

// Covers: an agent of rho's that a session on Claude Code starts, here from
// a script, runs on Claude Code too, on the session's model: with Claude's tools and rho's in place
// of those it lists, no subagents, the directories the session added and the
// AGENTS.md files. One Claude Code can't run runs on Rho, which the call's answer says. The Claude run holds a place in
// `agent_concurrency`: with one, the other waits for it, and both end.
// Owner: daemon delegation from Claude Code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_sessions_agents_run_on_claude_code_within_the_budget() {
    let stage = Stage::new();
    let sandbox = &stage.sandbox;
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let script = r#"
def start(agent):
    started = call_tool("agent", {"agent_id": agent, "prompt": "Work."})
    return [started["is_error"], "on Rho" in started["content"]]
result = [start("reviewer"), start("default")]
"#;
    stage.script(
        1,
        vec![call("start", "codemode", json!({"script": script})), end()],
    );
    let client = sandbox.start_daemon("tool-call").await;
    let added = stage.folder("api");
    std::fs::write(added.join("AGENTS.md"), "API-RULES").unwrap();
    std::fs::write(sandbox.isolated.rho_home().join("AGENTS.md"), "OWN-RULES").unwrap();
    let mut opening = on_claude_code(sandbox, stage.environment.clone(), /*parent*/ None);
    opening.params.setup.additional_directories = vec![added.clone()];
    opening.params.setup.model = Some(SetupModel::new(ModelRef {
        provider: "claude-code".to_owned(),
        model: "opus".to_owned(),
    }));
    let session = client
        .request::<SessionNewQueried>(&opening)
        .await
        .expect("the session opens on Claude Code")
        .session;
    let turn = stage.turn(&client, &session).await;
    let jobs = client
        .request::<JobList>(&JobListParams {})
        .await
        .unwrap()
        .jobs;
    let answers = journaled(&stage.file(1, "jsonl"), "mcp/message", Part::Reply);
    let waiting = jobs
        .iter()
        .find(|job| runs(job, "default"))
        .unwrap_or_else(|| panic!("no such run among {jobs:#?}; the script answered {answers:#?}"))
        .state;

    // The reviewer's, whose adapter waits for it.
    stage.script(2, vec![list_tools(), end()]);
    let reviewer = settled(sandbox, &client, |job| runs(job, "reviewer")).await;
    let other = settled(sandbox, &client, |job| runs(job, "default")).await;

    let mut given = stage.given(2, "session/new");
    for list in ["tools", "served"] {
        let names = given[list].as_array_mut().unwrap();
        names.sort_by_key(ToString::to_string);
    }
    let told: Value = answers
        .iter()
        .find_map(|reply| reply["result"]["content"][0]["text"].as_str())
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_else(|| panic!("the script answered {answers:#?}"));
    let model = std::fs::read_to_string(stage.file(2, "model")).unwrap();
    let shared = dirs::given(&stage, 2, "session/new", &["API-RULES", "OWN-RULES"]);
    assert_eq!(
        (
            turn,
            waiting,
            reviewer.state,
            other.state,
            told,
            given,
            shared,
            model.as_str(),
        ),
        (
            JobState::Completed,
            JobState::Queued,
            JobState::Completed,
            JobState::Completed,
            json!([[false, false], [false, true]]),
            json!({
                "lead": false,
                "names": true,
                "scripted": false,
                "tools": ["Bash", "Glob", "Grep", "Read"],
                "refused": ["Task", "Agent"],
                "effort": "high",
                "served": ["codemode", "process"],
            }),
            json!({"dirs": [[added]], "told": ["API-RULES", "OWN-RULES"]}),
            "opus",
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
