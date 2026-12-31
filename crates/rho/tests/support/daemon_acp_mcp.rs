//! The user's MCP servers in a daemon session on Claude Code: rho runs them
//! and the agent reaches them through the `codemode` rho serves it.

use pretty_assertions::assert_eq;

use rho_protocol::{
    methods::{JobList, SessionCancel, SessionMcp},
    JobListParams, JobState, SessionCancelParams, SessionMcpParams, SessionMcpStatus,
};

use super::{
    super::mcp_reload::Probe, fake_claude_journal, fake_claude_playing, journaled,
    new_claude_session, prompt, settled_job, Part, Sandbox,
};

// Covers: a Claude Code session in Plan opens while a server of the user's
// still starts, and lists it as connecting. A turn waits for the servers:
// cancelled meanwhile, it starts no agent, and the next one gives the agent
// a script that calls the server's tool. One that fails to start costs the
// others and the turn nothing. The agent's instructions name the connected
// server and the tools that reach it as Claude does. Kills: servers that
// never attach, a turn that runs without them, and a wait no cancel ends.
// Owner: daemon sessions on an external runtime (the user's MCP servers).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_session_reaches_the_users_mcp_servers() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_tools_mcp.json");
    let go = sandbox.workspace.parent().unwrap().join("go");
    let broken = "[mcp.servers.broken]\ntransport = \"stdio\"\ncommand = \"false\"\n";
    let held = Probe::new(&sandbox).held(&go);
    sandbox.set_config("plan", &format!("{held}{broken}"));
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let journal = fake_claude_journal(&sandbox);
    let servers = async || {
        let inventory = client
            .request::<SessionMcp>(&SessionMcpParams {
                session: session.clone(),
            })
            .await
            .unwrap();
        let rows: Vec<_> = inventory
            .servers
            .into_iter()
            .map(|server| (server.identity, server.status))
            .collect();
        (inventory.tool_sources_loading, rows)
    };

    let opened = servers().await;
    let cancel = async {
        sandbox
            .poll_until("the turn to wait for the servers", async || {
                let jobs = client.request::<JobList>(&JobListParams {}).await.unwrap();
                jobs.jobs
                    .iter()
                    .any(|job| job.state == JobState::Running)
                    .then_some(())
            })
            .await;
        client
            .request::<SessionCancel>(&SessionCancelParams {
                session: session.clone(),
            })
            .await
            .unwrap();
    };
    // The prompt's answer comes once its turn is past the wait.
    tokio::join!(prompt(&client, &session, "Stop.", &environment), cancel);
    let cancelled = settled_job(&sandbox, &client, &session).await.state;
    let agent_started = journal.exists();
    let release = async {
        std::fs::write(&go, "").unwrap();
    };
    tokio::join!(prompt(&client, &session, "Go.", &environment), release);
    let completed = settled_job(&sandbox, &client, &session).await.state;
    // Discovery and the listing, then the script.
    let replies = journaled(&journal, "mcp/message", Part::Reply);
    let instructions = journaled(&journal, "session/new", Part::Param("_meta"));
    let instructions = instructions[0]["systemPrompt"]["append"]
        .as_str()
        .expect("the session starts with rho's instructions");

    let rows = |probe, broken| vec![("broken".to_owned(), broken), ("probe".to_owned(), probe)];
    assert_eq!(
        (
            opened,
            (cancelled, agent_started),
            completed,
            replies[2]["result"]["content"][0]["text"].clone(),
            servers().await,
            [
                "`mcp__rho__codemode`",
                "- probe (`mcp__probe__*`)",
                "- broken"
            ]
            .map(|named| instructions.contains(named)),
        ),
        (
            (
                true,
                rows(SessionMcpStatus::Connecting, SessionMcpStatus::Connecting)
            ),
            (JobState::Cancelled, false),
            JobState::Completed,
            serde_json::json!(r#""found""#),
            (
                false,
                rows(SessionMcpStatus::Connected, SessionMcpStatus::Failed)
            ),
            [true, true, false],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
