//! The subagents Claude Code starts on its own over ACP v2, in a daemon
//! session or in a run the `agent` tool delegated to it, as child jobs of
//! the session's or the run's, through the real binary and a scripted
//! `claude-agent-acp`.

use pretty_assertions::assert_eq;
use rho_protocol::{ChildRole, JobState, JobSummary};
use serde_json::json;

use super::{
    acp_sessions::{
        fake_claude_journal, fake_claude_playing, journaled, new_claude_session, prompt, Part,
    },
    sessions::{settled, settled_job, Sandbox},
};

// Covers: a Claude Code session on an ACP v2 adapter turns Claude's own
// subagent tools on, and a subagent Claude starts in a turn is a child job of
// the session's job, of role `runtime`, shown as its title, that ends as the
// subagent goes idle, with a run of its own beside the session's subagents
// holding its reply.
// Owner: daemon runtime children (acp_turns/children.rs, subagents.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_sessions_own_subagent_is_a_child_job() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_v2_subagent.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    prompt(&client, &session, "Ask a subagent for pong.", &environment).await;
    let parent = settled_job(&sandbox, &client, &session).await;
    let child = settled(&sandbox, &client, |job| {
        job.child.as_ref().map(|child| child.role) == Some(ChildRole::Runtime)
    })
    .await;
    let reply = child
        .run
        .as_ref()
        .and_then(|run| {
            let status = sandbox
                .session_dir(&session)?
                .join("subagents")
                .join(run)
                .join("result.json");
            std::fs::read_to_string(status).ok()
        })
        .map(|status| {
            serde_json::from_str::<serde_json::Value>(&status).unwrap()["result"].clone()
        });
    // Claude's subagent tools among the tools the session asked for, and
    // the tools it kept off.
    let nested = journaled(
        &fake_claude_journal(&sandbox),
        "session/new",
        Part::Param("_meta"),
    )
    .into_iter()
    .map(|meta| {
        let options = &meta["claudeCode"]["options"];
        let tools: Vec<_> = options["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|tool| *tool == "Task" || *tool == "Agent")
            .cloned()
            .collect();
        (tools, options.get("disallowedTools").cloned())
    })
    .collect::<Vec<_>>();

    assert_eq!(
        (
            parent.state,
            child.parent.as_ref(),
            child.state,
            child.child.as_ref().and_then(|child| child.title.clone()),
            reply,
            nested,
        ),
        (
            JobState::Completed,
            Some(&parent.id),
            JobState::Completed,
            Some("Reply pong".to_owned()),
            Some(json!("pong")),
            vec![(vec![json!("Task"), json!("Agent")], None)],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Claude's subagent tools among those `meta`, a `session/new` `_meta`,
/// asks for, and the tools it keeps off.
fn nested_tools(meta: &serde_json::Value) -> (Vec<serde_json::Value>, Option<serde_json::Value>) {
    let options = &meta["claudeCode"]["options"];
    let tools = options["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|tool| *tool == "Task" || *tool == "Agent")
        .cloned()
        .collect();
    (tools, options.get("disallowedTools").cloned())
}

// Covers: a run the `agent` tool delegates to a Claude Code agent whose
// definition declares `Task` turns Claude's subagent tools on, and a
// subagent Claude starts in it is a child job of the run's job, of role
// `runtime`, with its reply; an agent that does not declare it keeps them
// off, and its subagent is not recorded.
// Owner: delegated runtime children (subagent_manager.rs,
// runtime_children.rs, daemon subagents.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delegated_claude_runs_own_subagent_is_its_child_job() {
    let cases = [
        (
            "declares Task",
            "[Read, Task]",
            (vec![json!("Task"), json!("Agent")], None),
            Some((JobState::Completed, Some("Reply pong".to_owned()))),
        ),
        (
            "declares no Task",
            "[Read]",
            (Vec::new(), Some(json!(["Task", "Agent"]))),
            None,
        ),
    ];
    for (name, tools, nested, recorded) in cases {
        let sandbox = Sandbox::new();
        let environment = fake_claude_playing(&sandbox, "session_v2_subagent.json");
        std::fs::create_dir_all(sandbox.isolated.rho_home().join("agents")).unwrap();
        std::fs::write(
            sandbox.isolated.rho_home().join("agents/claude-tasker.md"),
            format!(
                "---\nid: claude-tasker\ndescription: Claude Code agent that starts subagents\nruntime: claude-cli\ntools: {tools}\nprompt: replace\n---\nWork.\n"
            ),
        )
        .unwrap();
        sandbox.set_permission_mode("bypass");
        let client = sandbox.start_daemon("tool-call").await;
        let session = sandbox.new_session(&client).await;
        let call = json!({
            "id": "delegate",
            "name": "agent",
            "arguments": {"agent_id": "claude-tasker", "prompt": "Ask a subagent for pong."},
        });
        sandbox
            .prompt_tool_call_with_environment(&client, &session, &call, environment)
            .await;
        let delegated = settled(&sandbox, &client, |job| {
            job.child.as_ref().map(|child| child.role) == Some(ChildRole::Delegated)
        })
        .await;
        let jobs = client
            .request::<rho_protocol::methods::JobList>(&rho_protocol::JobListParams {})
            .await
            .unwrap()
            .jobs;
        let child: Option<&JobSummary> = jobs
            .iter()
            .find(|job| job.child.as_ref().map(|child| child.role) == Some(ChildRole::Runtime));
        let recorded_child = match child {
            Some(_) => Some(
                settled(&sandbox, &client, |job| {
                    job.child.as_ref().map(|child| child.role) == Some(ChildRole::Runtime)
                })
                .await,
            ),
            None => None,
        };
        let asked = journaled(
            &fake_claude_journal(&sandbox),
            "session/new",
            Part::Param("_meta"),
        );

        assert_eq!(
            (
                delegated.state,
                asked.iter().map(nested_tools).collect::<Vec<_>>(),
                recorded_child
                    .as_ref()
                    .map(|child| (child.parent.clone(), child.state)),
                recorded_child.and_then(|child| child.child.and_then(|child| child.title)),
            ),
            (
                JobState::Completed,
                vec![nested],
                recorded
                    .as_ref()
                    .map(|(state, _)| (Some(delegated.id.clone()), *state)),
                recorded.and_then(|(_, title)| title),
            ),
            "{name}; log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}
