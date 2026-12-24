//! The subagents Claude Code starts on its own over ACP v2, in a daemon
//! session or in a run the `agent` tool delegated to it, as child jobs of
//! the session's or the run's, through the real binary and a scripted
//! `claude-agent-acp`.

use pretty_assertions::assert_eq;
use rho_protocol::{methods::JobList, ChildRole, JobListParams, JobState, JobSummary, SessionId};
use serde_json::json;

use super::{
    acp_sessions::{
        fake_claude_journal, fake_claude_playing, journaled, new_claude_session, prompt, Part,
    },
    sessions::{settled, settled_job, Sandbox},
};

/// Whether `job` is of a child an agent runtime started on its own.
fn started_by_runtime(job: &JobSummary) -> bool {
    job.child.as_ref().map(|child| child.role) == Some(ChildRole::Runtime)
}

/// Whether `job` is of the child the fake's root starts, not of that
/// child's own.
fn the_child(job: &JobSummary) -> bool {
    started_by_runtime(job) && titled(job, "Reply pong")
}

fn the_grandchild(job: &JobSummary) -> bool {
    started_by_runtime(job) && titled(job, "Reply ping")
}

fn titled(job: &JobSummary, title: &str) -> bool {
    job.child.as_ref().and_then(|child| child.title.as_deref()) == Some(title)
}

/// The reply the run of `child`, a job of `session`'s, recorded beside the
/// session's subagents, if it is there.
fn reply_beside(
    sandbox: &Sandbox,
    session: &SessionId,
    child: &JobSummary,
) -> Option<serde_json::Value> {
    let status = sandbox
        .session_dir(session)?
        .join("subagents")
        .join(child.run.as_ref()?)
        .join("result.json");
    let status = std::fs::read_to_string(status).ok()?;
    Some(serde_json::from_str::<serde_json::Value>(&status).unwrap()["result"].clone())
}

/// Claude's subagent tools among those each `session/new` the fake heard
/// asked for, and the tools it kept off.
fn nested_tools(sandbox: &Sandbox) -> Vec<(Vec<serde_json::Value>, Option<serde_json::Value>)> {
    journaled(
        &fake_claude_journal(sandbox),
        "session/new",
        Part::Param("_meta"),
    )
    .iter()
    .map(|meta| {
        let options = &meta["claudeCode"]["options"];
        let tools = options["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|tool| *tool == "Task" || *tool == "Agent")
            .cloned()
            .collect();
        (tools, options.get("disallowedTools").cloned())
    })
    .collect()
}

// Covers: a Claude Code session on an ACP v2 adapter turns Claude's own
// subagent tools on, and a subagent Claude starts in a turn is a child job of
// the session's job, of role `runtime`, shown as its title, that ends as the
// subagent goes idle, with a run of its own beside the session's subagents
// holding its reply; the subagent that subagent starts is a child job of its
// job in turn.
// Owner: daemon runtime children (acp_turns/children.rs, subagents.rs,
// runtime_child_host.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_sessions_own_subagent_is_a_child_job() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_v2_subagent.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    prompt(&client, &session, "Ask a subagent for pong.", &environment).await;
    let parent = settled_job(&sandbox, &client, &session).await;
    let child = settled(&sandbox, &client, the_child).await;
    let grandchild = settled(&sandbox, &client, the_grandchild).await;

    assert_eq!(
        (
            parent.state,
            [&child, &grandchild].map(|job| (
                job.parent.clone(),
                job.state,
                reply_beside(&sandbox, &session, job)
            )),
            nested_tools(&sandbox),
        ),
        (
            JobState::Completed,
            [
                (
                    Some(parent.id.clone()),
                    JobState::Completed,
                    Some(json!("pong"))
                ),
                (
                    Some(child.id.clone()),
                    JobState::Completed,
                    Some(json!("ping"))
                ),
            ],
            vec![(vec![json!("Task"), json!("Agent")], None)],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a run the `agent` tool delegates to a Claude Code agent whose
// definition declares `Task` turns Claude's subagent tools on, and a
// subagent Claude starts in it is a child job of the run's job, of role
// `runtime`, with a run of its own beside the session's subagents holding
// its reply; an agent that does not declare it keeps them off, and the
// subagent its agent starts anyway (the script starts one) is not recorded.
// Owner: delegated runtime children (subagent_manager.rs, agent_executor.rs,
// runtime_child_host.rs, daemon subagents.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delegated_claude_runs_own_subagent_is_its_child_job() {
    let cases = [
        (
            "declares Task",
            "[Read, Task]",
            (vec![json!("Task"), json!("Agent")], None),
            Some(json!("pong")),
        ),
        (
            "declares no Task",
            "[Read]",
            (Vec::new(), Some(json!(["Task", "Agent"]))),
            None,
        ),
    ];
    for (name, tools, nested, reply) in cases {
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
        // The run's job lists its agent's children before it ends (the
        // daemon reads all the run told before recording how it ended), so
        // one listing after it ended has every child it will have.
        let listed = client
            .request::<JobList>(&JobListParams {})
            .await
            .unwrap()
            .jobs;
        let child = match listed.iter().any(started_by_runtime) {
            true => Some(settled(&sandbox, &client, the_child).await),
            false => None,
        };

        assert_eq!(
            (
                delegated.state,
                nested_tools(&sandbox),
                child
                    .as_ref()
                    .map(|child| (child.parent.clone(), child.state)),
                child.and_then(|child| reply_beside(&sandbox, &session, &child)),
            ),
            (
                JobState::Completed,
                vec![nested],
                reply
                    .is_some()
                    .then(|| (Some(delegated.id.clone()), JobState::Completed)),
                reply,
            ),
            "{name}; log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}
