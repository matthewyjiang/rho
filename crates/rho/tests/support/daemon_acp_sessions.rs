//! Daemon sessions an agent on an external runtime runs over ACP, through
//! the real binary and a scripted `agy`: one agent process per turn, each
//! turn after the first resuming the agent's own session.

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, SessionCancel, SessionConfigure, SessionFork, SessionNew, SessionPrompt},
    Client, ClientEnvironment, ClientError, ContentBlock, ErrorCode, JobListParams, JobState,
    PermissionMode, SessionCancelParams, SessionChange, SessionConfigureParams, SessionEvent,
    SessionForkParams, SessionId, SessionNewParams, SessionPromptParams, SessionSetup,
};

use super::sessions::{
    fake_antigravity_journal, fake_antigravity_playing, settled_job, Follower, Sandbox,
};

/// What the scripted agent of `session.json` replies in a process that
/// opened its session, and in one that resumed it.
const FIRST_REPLY: &str = "rho-antigravity-session-first";
const RESUMED_REPLY: &str = "rho-antigravity-session-resumed";

/// A daemon session `antigravity-worker` runs, opened from `environment`,
/// whose `agy` plays the script that environment found.
async fn new_agent_session(
    sandbox: &Sandbox,
    client: &Client,
    environment: ClientEnvironment,
) -> SessionId {
    client
        .request::<SessionNew>(&SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment,
            agent: Some("antigravity-worker".to_owned()),
            setup: SessionSetup::default(),
            parent: None,
            grant: None,
            worktree: false,
        })
        .await
        .expect("the agent's session opens")
        .session
}

/// A person's prompt `text` to `session`, from `environment`, which the
/// session's runs inherit.
async fn prompt(client: &Client, session: &SessionId, text: &str, environment: &ClientEnvironment) {
    client
        .request::<SessionPrompt>(&SessionPromptParams {
            author: rho_protocol::PromptAuthor::Person,
            session: session.clone(),
            content: vec![ContentBlock::Text { text: text.into() }],
            timeout_ms: None,
            environment: environment.clone(),
            idempotency_key: None,
            grant: None,
        })
        .await
        .expect("the prompt starts a turn");
}

/// The ACP methods the scripted agent heard, in order, with the session
/// each `session/resume` named. A last line without its newline is one the
/// agent is still writing, and is left out: the agent appends each line in
/// one write, so every line before it is whole.
fn heard(journal: &Path) -> Vec<String> {
    std::fs::read_to_string(journal)
        .unwrap_or_default()
        .split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'))
        .filter_map(|line| {
            let entry: serde_json::Value = serde_json::from_str(line).unwrap();
            let request = entry.get("request")?;
            let method = request["method"].as_str()?;
            Some(match method {
                "session/resume" => format!("{method} {}", request["params"]["sessionId"]),
                _ => method.to_owned(),
            })
        })
        .collect()
}

/// The prompts and the agent's whole messages `events` show, in order.
fn conversation(events: &[SessionEvent]) -> Vec<String> {
    let mut shown: Vec<String> = Vec::new();
    let mut in_message = false;
    for event in events {
        match event {
            SessionEvent::UserMessage { content, .. } => {
                in_message = false;
                shown.extend(content.iter().filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(format!("person: {text}")),
                    _ => None,
                }));
            }
            SessionEvent::AgentMessageChunk { text, .. } if in_message => {
                shown.last_mut().unwrap().push_str(text);
            }
            SessionEvent::AgentMessageChunk { text, .. } => {
                in_message = true;
                shown.push(format!("agent: {text}"));
            }
            _ => in_message = false,
        }
    }
    shown
}

// Covers: a daemon session an ACP agent runs keeps its conversation across
// turns and across a daemon restart: the first turn opens the agent's
// session, every later one resumes it in a new process, and a client that
// attaches after the restart sees every turn the agent's journal holds.
// Owner: daemon sessions on an external runtime (acp_turns).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_session_resumes_its_conversation_each_turn() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session.json");
    // Antigravity runs only in modes whose permissions it can enforce.
    sandbox.set_permission_mode("bypass");
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = new_agent_session(&sandbox, &client, environment.clone()).await;

    prompt(&client, &session, "Remember ZEBRA.", &environment).await;
    let first = settled_job(&sandbox, &client, &session).await.state;
    prompt(&client, &session, "What was it?", &environment).await;
    let second = settled_job(&sandbox, &client, &session).await.state;

    // Killed, as a crash would: the next daemon reopens it from its file.
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    prompt(&client, &session, "Still there?", &environment).await;
    let after_restart = settled_job(&sandbox, &client, &session).await.state;
    let (mut follower, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    let shown: Vec<SessionEvent> = follower.leave().await.into_iter().map(|(_, e)| e).collect();
    let records = sandbox.session_records(&session);
    let journal = fake_antigravity_journal(&sandbox);

    let resumed = r#"session/resume "scripted-session""#.to_owned();
    assert_eq!(
        (
            (first, second, after_restart),
            records[0]["engine"]["kind"].clone(),
            heard(&journal)
                .into_iter()
                .filter(|method| method.starts_with("session/new")
                    || method.starts_with("session/resume")
                    || method == "session/prompt")
                .collect::<Vec<_>>(),
            conversation(&shown),
        ),
        (
            (
                JobState::Completed,
                JobState::Completed,
                JobState::Completed
            ),
            serde_json::json!("acp_session"),
            vec![
                "session/new".to_owned(),
                "session/prompt".to_owned(),
                resumed.clone(),
                "session/prompt".to_owned(),
                resumed,
                "session/prompt".to_owned(),
            ],
            vec![
                "person: Remember ZEBRA.".to_owned(),
                format!("agent: {FIRST_REPLY}"),
                "person: What was it?".to_owned(),
                format!("agent: {RESUMED_REPLY}"),
                "person: Still there?".to_owned(),
                format!("agent: {RESUMED_REPLY}"),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a cancel reaches the agent's turn, which ends cancelled, and the
// session takes its next prompt, which resumes the agent's session.
// Owner: daemon sessions on an external runtime (acp_turns).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_ends_an_agents_turn_and_the_session_goes_on() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session_hang.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_agent_session(&sandbox, &client, environment.clone()).await;
    let journal = fake_antigravity_journal(&sandbox);

    prompt(&client, &session, "Wait.", &environment).await;
    sandbox
        .poll_until("the agent to take the prompt", async || {
            heard(&journal)
                .iter()
                .any(|method| method == "session/prompt")
                .then_some(())
        })
        .await;
    client
        .request::<SessionCancel>(&SessionCancelParams {
            session: session.clone(),
        })
        .await
        .unwrap();
    let cancelled = settled_job(&sandbox, &client, &session).await.state;
    prompt(&client, &session, "Wait again.", &environment).await;
    sandbox
        .poll_until("the agent to take the second prompt", async || {
            (heard(&journal)
                .iter()
                .filter(|method| *method == "session/prompt")
                .count()
                == 2)
                .then_some(())
        })
        .await;
    client
        .request::<SessionCancel>(&SessionCancelParams {
            session: session.clone(),
        })
        .await
        .unwrap();
    let cancelled_again = settled_job(&sandbox, &client, &session).await.state;
    let jobs = client.request::<JobList>(&JobListParams {}).await.unwrap();

    assert_eq!(
        (
            cancelled,
            cancelled_again,
            heard(&journal)
                .into_iter()
                .filter(|method| method.starts_with("session/resume") || method == "session/cancel")
                .collect::<Vec<_>>(),
            jobs.jobs.len(),
        ),
        (
            JobState::Cancelled,
            JobState::Cancelled,
            vec![
                "session/cancel".to_owned(),
                r#"session/resume "scripted-session""#.to_owned(),
                "session/cancel".to_owned(),
            ],
            1,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: what only Rho's own loop can do is refused for a session an
// agent runs, rather than silently ignored: a permission mode a person
// sets, which may be stricter than the agent's, and a fork, whose
// conversation the agent keeps.
// Owner: daemon sessions on an external runtime (engine refusals).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_session_refuses_what_only_rhos_loop_does() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_agent_session(&sandbox, &client, environment.clone()).await;
    prompt(&client, &session, "Remember ZEBRA.", &environment).await;
    settled_job(&sandbox, &client, &session).await;

    let planned = client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change: SessionChange::PermissionMode {
                mode: PermissionMode::Plan,
            },
        })
        .await
        .map(|configured| configured.options.permission_mode.current)
        .map_err(|error| error.error_code());
    let forked = client
        .request::<SessionFork>(&SessionForkParams {
            session: session.clone(),
            environment,
            setup: SessionSetup::default(),
        })
        .await
        .map(drop)
        .map_err(|error| error.error_code());

    assert_eq!(
        (planned, forked),
        (
            Err(Some(ErrorCode::InvalidParams)),
            Err(Some(ErrorCode::SessionOpenFailed)),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: the daemon's stop cancels an agent's turn under way, which the
// agent hears as `session/cancel`, and the turn's job ends interrupted, as a
// Rho turn the stop cuts short does.
// Owner: daemon sessions on an external runtime (stop).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_stop_cancels_an_agents_turn() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session_hang.json");
    sandbox.set_permission_mode("bypass");
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = new_agent_session(&sandbox, &client, environment.clone()).await;
    let journal = fake_antigravity_journal(&sandbox);
    prompt(&client, &session, "Wait.", &environment).await;
    sandbox
        .poll_until("the agent to take the prompt", async || {
            heard(&journal)
                .iter()
                .any(|method| method == "session/prompt")
                .then_some(())
        })
        .await;

    drop(client);
    let stop = sandbox
        .rho("tool-call")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    let state = settled_job(&sandbox, &client, &session).await.state;

    assert_eq!(
        (
            stop.success(),
            heard(&journal).contains(&"session/cancel".to_owned()),
            state,
        ),
        (true, true, JobState::Interrupted),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a new agent session whose open is refused after its file was
// written, here for the permission mode chosen for the sessions its parent
// starts, which the agent cannot take, leaves no session saved.
// Owner: daemon sessions on an external runtime (refused opens).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_agent_session_leaves_nothing_saved() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: parent.clone(),
            change: SessionChange::StartedSessionPermissionMode {
                mode: Some(PermissionMode::Plan),
            },
        })
        .await
        .unwrap();

    let opened = client
        .request::<SessionNew>(&SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment,
            agent: Some("antigravity-worker".to_owned()),
            setup: SessionSetup::default(),
            parent: Some(parent.clone()),
            grant: None,
            worktree: false,
        })
        .await
        .map(drop)
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => error.error_code(),
            error => panic!("the open failed outside the protocol: {error}"),
        });
    // The parent saved nothing either: it was never prompted.
    let saved: Vec<_> = walkdir(&sandbox.isolated.rho_home().join("sessions"))
        .into_iter()
        .filter(|path| path.file_name().is_some_and(|name| name == "session.jsonl"))
        .collect();

    assert_eq!(
        (opened, saved),
        (Err(Some(ErrorCode::SessionOpenFailed)), Vec::new()),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Every file below `root`, none when it does not exist.
fn walkdir(root: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flat_map(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walkdir(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}
