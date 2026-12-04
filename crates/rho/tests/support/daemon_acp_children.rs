//! The subagents Claude Code starts on its own in a daemon session over ACP
//! v2, as child jobs of the session's, through the real binary and a
//! scripted `claude-agent-acp`.

use pretty_assertions::assert_eq;
use rho_protocol::{ChildRole, JobState};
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
