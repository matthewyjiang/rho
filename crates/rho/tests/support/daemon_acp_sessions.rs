//! Daemon sessions an agent on an external runtime runs over ACP, through
//! the real binary and a scripted `agy`: one agent process per turn, each
//! turn after the first resuming the agent's own session.

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        JobList, ModelRefresh, RuntimeList, SessionAnswer, SessionCancel, SessionConfigure,
        SessionFork, SessionHooksReload, SessionInspect, SessionMcpReload, SessionNew,
        SessionNewQueried, SessionPrompt, SessionSteer, SessionTree,
    },
    AgentRuntime, ApprovalAsk, ApprovalSource, Ask, Client, ClientEnvironment, ClientError,
    ContentBlock, EngineUnsupported, ErrorCode, InputAnswer, InputRequest, JobListParams, JobState,
    ModelChoice, ModelRef, ModelRefreshParams, Operation, PermissionMode, ReasoningLevel,
    RuntimeListParams, RuntimeModels, SessionAnswerParams, SessionCancelParams, SessionCapability,
    SessionChange, SessionConfigureParams, SessionEvent, SessionForkParams,
    SessionHooksReloadParams, SessionId, SessionInspectParams, SessionMcpReloadParams,
    SessionNewParams, SessionNewQuery, SessionPromptParams, SessionReport, SessionSetup,
    SessionSteerParams, SessionTreeParams, SetupModel, ToolCallId, TurnErrorKind, TurnOutcome,
};

use super::sessions::{
    fake_antigravity_journal, fake_antigravity_playing, settled_job, Follower, Sandbox,
};

/// What the scripted agent of `session.json` replies in a process that
/// opened its session, and in one that resumed it.
const FIRST_REPLY: &str = "rho-antigravity-session-first";
const RESUMED_REPLY: &str = "rho-antigravity-session-resumed";

/// A daemon session on Antigravity, opened from `environment`, whose
/// `agy` plays the script that environment found.
async fn new_agent_session(
    sandbox: &Sandbox,
    client: &Client,
    environment: ClientEnvironment,
) -> SessionId {
    client
        .request::<SessionNewQueried>(&on_antigravity(sandbox, environment, /*parent*/ None))
        .await
        .expect("the agent's session opens")
        .session
}

/// `rho/session/new` of a session on Antigravity in `sandbox`'s workspace,
/// from `environment`, started by `parent`.
pub(super) fn on_antigravity(
    sandbox: &Sandbox,
    environment: ClientEnvironment,
    parent: Option<SessionId>,
) -> SessionNewQuery {
    on_runtime(AgentRuntime::Antigravity, sandbox, environment, parent)
}

/// A new daemon session on Claude Code in the sandbox's workspace, from
/// `environment`, started by session `parent` if any.
pub(super) fn on_claude_code(
    sandbox: &Sandbox,
    environment: ClientEnvironment,
    parent: Option<SessionId>,
) -> SessionNewQuery {
    on_runtime(AgentRuntime::ClaudeCli, sandbox, environment, parent)
}

/// A new daemon session on `runtime` in the sandbox's workspace, from
/// `environment`, started by session `parent` if any.
fn on_runtime(
    runtime: AgentRuntime,
    sandbox: &Sandbox,
    environment: ClientEnvironment,
    parent: Option<SessionId>,
) -> SessionNewQuery {
    SessionNewQuery::new(
        SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment,
            agent: None,
            setup: SessionSetup::default(),
            parent,
            grant: None,
            worktree: false,
        },
        Some(runtime),
    )
}

/// The capabilities `session`'s engine event advertises off, as a client
/// attaching to it reads them.
async fn advertised_off(sandbox: &Sandbox, session: &SessionId) -> Vec<SessionCapability> {
    let (mut follower, _) = Follower::attach(sandbox, session, Vec::new(), None).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::Engine { .. }))
        .await;
    let Some((_, SessionEvent::Engine { capabilities, .. })) = follower.leave().await.pop() else {
        unreachable!("read until the engine event");
    };
    capabilities
        .into_iter()
        .filter(|status| status.unavailable.is_some())
        .map(|status| status.capability)
        .collect()
}

/// Asks `session` for what needs `capability`, as a client offering it
/// would, and returns how the daemon refused it: its code and the
/// capability its data names.
async fn ask(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    environment: &ClientEnvironment,
    capability: SessionCapability,
) -> Result<(), (Option<ErrorCode>, Option<SessionCapability>)> {
    let change = |change: SessionChange| SessionConfigureParams {
        session: session.clone(),
        change,
    };
    let model = |provider: &str| ModelRef {
        provider: provider.to_owned(),
        model: "gemini-3.8-flash".to_owned(),
    };
    let asked = match capability {
        SessionCapability::Rewind => client
            .request::<SessionTree>(&SessionTreeParams::new(session.clone()))
            .await
            .map(drop),
        SessionCapability::Fork => client
            .request::<SessionConfigure>(&change(SessionChange::SelectNode {
                node: "0".to_owned(),
            }))
            .await
            .map(drop),
        SessionCapability::SideChat => client
            .request::<SessionFork>(&SessionForkParams {
                session: session.clone(),
                environment: environment.clone(),
                setup: SessionSetup::default(),
            })
            .await
            .map(drop),
        SessionCapability::Compact => client
            .request::<SessionConfigure>(&change(SessionChange::ModelAfterCompaction {
                model: model("antigravity"),
                auth: None,
            }))
            .await
            .map(drop),
        // A model of the runtime the session runs on.
        SessionCapability::SwitchModel => client
            .request::<SessionConfigure>(&change(SessionChange::Model {
                model: model("antigravity"),
                auth: None,
                setup: false,
            }))
            .await
            .map(drop),
        SessionCapability::ModelSettings => client
            .request::<SessionConfigure>(&change(SessionChange::Reasoning {
                level: ReasoningLevel::High,
            }))
            .await
            .map(drop),
        SessionCapability::PermissionMode => client
            .request::<SessionConfigure>(&change(SessionChange::PermissionMode {
                mode: PermissionMode::Plan,
            }))
            .await
            .map(drop),
        SessionCapability::AddDirectory => client
            .request::<SessionConfigure>(&change(SessionChange::AddDirectory {
                path: sandbox.workspace.clone(),
            }))
            .await
            .map(drop),
        SessionCapability::AddContext => client
            .request::<SessionConfigure>(&change(SessionChange::Context {
                text: "context".to_owned(),
                display: "context".to_owned(),
            }))
            .await
            .map(drop),
        SessionCapability::Delegation => client
            .request::<SessionConfigure>(&change(SessionChange::AgentCatalog))
            .await
            .map(drop),
        SessionCapability::McpReload => client
            .request::<SessionMcpReload>(&SessionMcpReloadParams::new(session.clone()))
            .await
            .map(drop),
        SessionCapability::Hooks => client
            .request::<SessionHooksReload>(&SessionHooksReloadParams::new(session.clone()))
            .await
            .map(drop),
        SessionCapability::ContextReports => client
            .request::<SessionInspect>(&SessionInspectParams {
                session: session.clone(),
                report: SessionReport::Context,
            })
            .await
            .map(drop),
        SessionCapability::Attachments => client
            .request::<SessionPrompt>(&SessionPromptParams {
                author: rho_protocol::PromptAuthor::Person,
                session: session.clone(),
                content: vec![ContentBlock::Image {
                    mime_type: "image/png".to_owned(),
                    data: "iVBORw0KGgo=".to_owned(),
                }],
                timeout_ms: None,
                environment: environment.clone(),
                idempotency_key: None,
                grant: None,
            })
            .await
            .map(drop),
        SessionCapability::Steer => client
            .request::<SessionSteer>(&SessionSteerParams {
                session: session.clone(),
                text: "steer".to_owned(),
            })
            .await
            .map(drop),
        // A model of a runtime the session does not run on.
        SessionCapability::SwitchRuntime => client
            .request::<SessionConfigure>(&change(SessionChange::Model {
                model: model("claude-code"),
                auth: None,
                setup: false,
            }))
            .await
            .map(drop),
        SessionCapability::RuntimeOptions => client
            .request::<SessionConfigure>(&change(SessionChange::RuntimeOptions {
                options: [("platform".to_owned(), "macos".to_owned())].into(),
            }))
            .await
            .map(drop),
        other => panic!("no request here needs {other:?}; add one"),
    };
    asked.map_err(|error| match error {
        ClientError::Rpc { error, .. } => (
            error.error_code(),
            error
                .data
                .and_then(|data| serde_json::from_value::<EngineUnsupported>(data).ok())
                .map(|refused| refused.capability),
        ),
        error => panic!("the request failed outside the protocol: {error}"),
    })
}

/// A person's prompt `text` to `session`, from `environment`, which the
/// session's runs inherit.
pub(super) async fn prompt(
    client: &Client,
    session: &SessionId,
    text: &str,
    environment: &ClientEnvironment,
) {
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

/// The entries of the scripted agent's journal, in order. A last line
/// without its newline is one the agent is still writing, and is left out:
/// the agent appends each line in one write, so every line before it is
/// whole.
fn journal_entries(journal: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(journal)
        .unwrap_or_default()
        .split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The ACP methods the scripted agent heard, in order, with the session
/// each `session/resume` or `session/load` named.
fn heard(journal: &Path) -> Vec<String> {
    journal_entries(journal)
        .into_iter()
        .filter_map(|entry| {
            let request = entry.get("request")?;
            let method = request["method"].as_str()?;
            Some(match method {
                "session/resume" | "session/load" => {
                    format!("{method} {}", request["params"]["sessionId"])
                }
                _ => method.to_owned(),
            })
        })
        .collect()
}

/// The prompts and the agent's whole messages `events` show, in order.
pub(super) fn conversation(events: &[SessionEvent]) -> Vec<String> {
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
// session, every later one reopens it in a new process, with
// `session/resume` or, for an agent that lacks it, `session/load`, and a
// client that attaches after the restart sees every turn once, without what
// the load replayed.
// Owner: daemon sessions on an external runtime (acp_turns).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_session_resumes_its_conversation_each_turn() {
    for (script, reopens_with) in [
        ("session.json", "session/resume"),
        ("session_load.json", "session/load"),
    ] {
        keeps_its_conversation(script, reopens_with).await;
    }
}

/// Two turns, a daemon killed and restarted, and a third turn, on an agent
/// that plays `script` and reopens its session with `reopens_with`.
async fn keeps_its_conversation(script: &str, reopens_with: &str) {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, script);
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

    let tool_calls = shown
        .iter()
        .filter(|event| matches!(event, SessionEvent::ToolCall(_)))
        .count();
    let reopened = format!(r#"{reopens_with} "scripted-session""#);
    assert_eq!(
        (
            (first, second, after_restart),
            records[0]["engine"]["kind"].clone(),
            heard(&journal)
                .into_iter()
                .filter(|method| method.starts_with("session/new")
                    || method.starts_with(reopens_with)
                    || method == "session/prompt")
                .collect::<Vec<_>>(),
            conversation(&shown),
            tool_calls,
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
                reopened.clone(),
                "session/prompt".to_owned(),
                reopened,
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
            0,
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

// Covers: every capability a session's engine event advertises off is
// refused, typed, naming it, and what it advertises on is taken, so what
// clients grey out and what the daemon refuses cannot disagree: on
// Antigravity everything rho's loop alone does is off, as are its runtime
// options once its first turn started, and a model of its own and a
// permission mode are on, a mode its runtime cannot enforce still
// refused; on rho's loop only runtime options, which it takes none of, are
// off.
// Owner: daemon session capabilities (capabilities.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_session_advertises_off_is_refused_typed() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let agents = new_agent_session(&sandbox, &client, environment.clone()).await;
    // A fork starts from the saved conversation, which the first turn saves.
    prompt(&client, &agents, "Remember ZEBRA.", &environment).await;
    settled_job(&sandbox, &client, &agents).await;
    let rhos = sandbox.new_session(&client).await;

    let mut off = Vec::new();
    let mut refused = Vec::new();
    for session in [&agents, &rhos] {
        let advertised = advertised_off(&sandbox, session).await;
        for &capability in &advertised {
            let asked = ask(&sandbox, &client, session, &environment, capability).await;
            refused.push((capability, asked));
        }
        off.push(advertised);
    }
    let mut taken = Vec::new();
    for capability in [
        SessionCapability::SwitchModel,
        SessionCapability::PermissionMode,
        SessionCapability::Attachments,
    ] {
        let asked = ask(&sandbox, &client, &agents, &environment, capability).await;
        taken.push((capability, asked));
    }
    settled_job(&sandbox, &client, &agents).await;
    let unenforced = client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: agents.clone(),
            change: SessionChange::PermissionMode {
                mode: PermissionMode::Supervised,
            },
        })
        .await
        .map(drop)
        .map_err(|error| error.error_code());
    let expected: Vec<_> = off
        .iter()
        .flatten()
        .map(|&capability| {
            (
                capability,
                Err((Some(ErrorCode::EngineUnsupported), Some(capability))),
            )
        })
        .collect();

    use SessionCapability as Can;
    assert_eq!(
        (off, refused, taken, unenforced),
        (
            vec![
                vec![
                    Can::Rewind,
                    Can::Fork,
                    Can::SideChat,
                    Can::Compact,
                    Can::ModelSettings,
                    Can::AddDirectory,
                    Can::AddContext,
                    Can::Delegation,
                    Can::McpReload,
                    Can::Hooks,
                    Can::ContextReports,
                    Can::SwitchRuntime,
                    Can::RuntimeOptions,
                ],
                vec![Can::RuntimeOptions],
            ],
            expected,
            vec![
                (Can::SwitchModel, Ok(())),
                (Can::PermissionMode, Ok(())),
                (Can::Attachments, Ok(())),
            ],
            Err(Some(ErrorCode::InvalidParams)),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session whose ACP adapter turns out to take no images stops
// advertising attachments once a turn ran it, live to a client attached
// across the turn and on a fresh attach, and refuses an image prompt typed
// before a turn starts, where it offered them before it knew.
// Owner: daemon session capabilities (capabilities.rs, the adapter cache).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_whose_adapter_takes_no_images_stops_offering_them() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session_no_images.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_agent_session(&sandbox, &client, environment.clone()).await;
    let offers = |off: Vec<SessionCapability>| !off.contains(&SessionCapability::Attachments);
    let before = offers(advertised_off(&sandbox, &session).await);
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    prompt(&client, &session, "Remember ZEBRA.", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    // The client attached across the turn hears it live.
    live.read_until(|event| match event {
        SessionEvent::Engine { capabilities, .. } => capabilities.iter().any(|status| {
            status.capability == SessionCapability::Attachments && status.unavailable.is_some()
        }),
        _ => false,
    })
    .await;
    live.leave().await;
    let after = offers(advertised_off(&sandbox, &session).await);
    let image = ask(
        &sandbox,
        &client,
        &session,
        &environment,
        SessionCapability::Attachments,
    )
    .await;

    assert_eq!(
        (before, after, image),
        (
            true,
            false,
            Err((
                Some(ErrorCode::EngineUnsupported),
                Some(SessionCapability::Attachments)
            )),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: an agent of the user's on another runtime than rho's does not
// run a daemon session; the refusal names it and its runtime, so a client
// can open the session on that runtime instead.
// Owner: daemon sessions on an external runtime (refused opens).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_users_agent_of_another_runtime_runs_no_session() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;

    let opened = client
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
        .map(drop)
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => (error.error_code(), error.data),
            error => panic!("the open failed outside the protocol: {error}"),
        });

    assert_eq!(
        opened,
        Err((
            Some(ErrorCode::AgentNotForSessions),
            Some(serde_json::json!({
                "agent": "antigravity-worker",
                "runtime": "antigravity",
            })),
        )),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a turn whose agent cannot resume the session's conversation
// fails as `conversation_not_restored`, so a client can offer to start
// fresh; here the agent advertises neither `session/resume` nor
// `session/load`.
// Owner: daemon sessions on an external runtime (acp_turns).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_the_agent_cannot_resume_fails_typed() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session_unresumable.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_agent_session(&sandbox, &client, environment.clone()).await;
    prompt(&client, &session, "Remember ZEBRA.", &environment).await;
    let first = settled_job(&sandbox, &client, &session).await.state;
    let (mut follower, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }

    prompt(&client, &session, "What was it?", &environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let ended = follower
        .leave()
        .await
        .into_iter()
        .rev()
        .find_map(|(_, event)| match event {
            SessionEvent::TurnEnded {
                outcome: TurnOutcome::Failed { error },
                ..
            } => Some(error.kind),
            _ => None,
        });

    assert_eq!(
        (first, ended),
        (
            JobState::Completed,
            Some(TurnErrorKind::ConversationNotRestored)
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

// Covers: a refused runtime mode adds neither a worktree nor a branch,
// whether asked for, configured, or inherited. An explicit override wins.
// Owner: daemon session creation before worktree allocation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_mode_adds_no_worktree_or_branch() {
    use super::git_repo::{git, init_repo};

    let sandbox = Sandbox::new();
    let repo = &sandbox.workspace;
    init_repo(repo);
    sandbox.set_permission_mode("plan");
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: parent.clone(),
            change: SessionChange::StartedSessionPermissionMode {
                mode: Some(PermissionMode::Supervised),
            },
        })
        .await
        .unwrap();
    let mut inherited = on_antigravity(
        &sandbox,
        fake_antigravity_playing(&sandbox, "session.json"),
        Some(parent),
    );
    inherited.params.worktree = true;
    let mut configured = on_runtime(
        AgentRuntime::Devin,
        &sandbox,
        super::devin_sessions::fake_devin(&sandbox),
        /*parent*/ None,
    );
    configured.params.worktree = true;
    let asked = configured
        .clone()
        .permission_mode(PermissionMode::AllowEdits);
    let checkouts = || {
        (
            git(repo, &["worktree", "list", "--porcelain"]),
            git(repo, &["branch", "--list"]),
        )
    };
    let before = checkouts();
    let unsupported = |mode| {
        Some(
            serde_json::to_value(rho_protocol::PermissionModeUnsupported::new(
                AgentRuntime::Devin,
                mode,
                vec![PermissionMode::Bypass],
            ))
            .unwrap(),
        )
    };
    for (query, code, data) in [
        (
            &asked,
            ErrorCode::PermissionModeUnsupported,
            unsupported(PermissionMode::AllowEdits),
        ),
        (
            &configured,
            ErrorCode::PermissionModeUnsupported,
            unsupported(PermissionMode::Plan),
        ),
        (&inherited, ErrorCode::SessionOpenFailed, None),
    ] {
        let Err(ClientError::Rpc { error, .. }) = client.request::<SessionNewQueried>(query).await
        else {
            panic!("expected a refused open");
        };
        assert_eq!((error.error_code(), error.data), (Some(code), data));
    }
    assert_eq!(checkouts(), before);

    let opened = client
        .request::<SessionNewQueried>(&inherited.permission_mode(PermissionMode::Bypass))
        .await
        .unwrap();
    let worktree = opened.worktree.unwrap();
    assert_eq!(
        git(&worktree.path, &["branch", "--show-current"]),
        worktree.branch
    );
}

// Covers: a new agent session whose open is refused after its file was
// written, here for the permission mode chosen for the sessions its parent
// starts, which the agent cannot take (Supervised, with nobody to attend
// it), leaves no session saved.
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
                mode: Some(PermissionMode::Supervised),
            },
        })
        .await
        .unwrap();

    // The parent's child choice is durable before its first prompt.
    let transcripts = || {
        let mut paths = walkdir(&sandbox.isolated.rho_home().join("sessions"));
        paths.retain(|path| path.file_name().is_some_and(|name| name == "session.jsonl"));
        paths.sort();
        paths
    };
    let before = transcripts();
    let opened = client
        .request::<SessionNewQueried>(&on_antigravity(&sandbox, environment, Some(parent.clone())))
        .await
        .map(drop)
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => error.error_code(),
            error => panic!("the open failed outside the protocol: {error}"),
        });
    assert_eq!(
        (opened, transcripts()),
        (Err(Some(ErrorCode::SessionOpenFailed)), before),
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

/// A daemon session on Claude Code, opened by a person from `environment`.
pub(super) async fn new_claude_session(
    sandbox: &Sandbox,
    client: &Client,
    environment: ClientEnvironment,
) -> SessionId {
    client
        .request::<SessionNewQueried>(&on_claude_code(sandbox, environment, /*parent*/ None))
        .await
        .expect("the agent's session opens")
        .session
}

/// The environment of a client whose `claude-agent-acp` plays `script`, a
/// file among the committed ones in `tests/fixtures/claude_acp`, or one by
/// its absolute path, signed in, appending what it heard and answered to
/// [`fake_claude_journal`].
pub(super) fn fake_claude_playing(sandbox: &Sandbox, script: &str) -> ClientEnvironment {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude_acp");
    let bin = sandbox.workspace.parent().unwrap().join("fake-claude-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let adapter = bin.join("claude-agent-acp");
    rho_tui_pty::write_program(
        &adapter,
        &format!(
            "#!/bin/sh\nif [ \"${{1-}}\" = \"--cli\" ]; then printf '%s\\n' '{{\"loggedIn\":true}}'; exit 0; fi\nprintf '%s\\n' \"${{ANTHROPIC_MODEL-}}\" >> '{}'\nRHO_TUI_TEST_MODE=matrix exec '{}' __acp-fixture-agent --script '{}' --journal '{}'\n",
            bin.join(CLAUDE_MODELS).display(),
            env!("CARGO_BIN_EXE_rho"),
            fixtures.join(script).display(),
            fake_claude_journal(sandbox).display(),
        ),
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    sandbox
        .client_environment()
        .into_iter()
        .filter(|(name, _)| name != "PATH")
        .chain([("PATH".to_owned(), path)])
        .collect()
}

/// The file in the fake Claude's folder where each of its processes notes
/// the model it was started on (`ANTHROPIC_MODEL`), a line each.
const CLAUDE_MODELS: &str = "models";

/// Where the scripted Claude of [`fake_claude_playing`] appends what it
/// heard and answered, as JSON lines.
pub(super) fn fake_claude_journal(sandbox: &Sandbox) -> std::path::PathBuf {
    sandbox
        .workspace
        .parent()
        .unwrap()
        .join("fake-claude-bin/journal.jsonl")
}

/// What [`journaled`] reads of each entry for a method.
#[derive(Clone, Copy)]
pub(super) enum Part<'a> {
    /// The request's `params` at this field.
    Param(&'a str),
    /// The result the agent's reply carried.
    Reply,
}

/// What the scripted agent's journal shows of `method`, as `part` says.
pub(super) fn journaled(journal: &Path, method: &str, part: Part<'_>) -> Vec<serde_json::Value> {
    journal_entries(journal)
        .into_iter()
        .filter_map(
            |entry| match (part, entry.get("request"), entry.get("reply")) {
                (Part::Param(field), Some(request), _) if request["method"] == method => {
                    Some(request["params"][field].clone())
                }
                (Part::Reply, _, Some(reply)) if reply["method"] == method => {
                    Some(reply["result"].clone())
                }
                _ => None,
            },
        )
        .collect()
}

/// The next input request `follower` sees open.
pub(super) async fn next_input(follower: &mut Follower) -> InputRequest {
    follower
        .read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
        .await;
    match follower.events.last().map(|(_, event)| event) {
        Some(SessionEvent::InputRequested { request }) => (**request).clone(),
        other => panic!("expected an input request, saw {other:?}"),
    }
}

pub(super) async fn answer(
    client: &Client,
    session: &SessionId,
    request: &InputRequest,
    answer: InputAnswer,
) {
    client
        .request::<SessionAnswer>(&SessionAnswerParams {
            session: session.clone(),
            request: request.id,
            answer,
        })
        .await
        .expect("the request takes the answer");
}

// Covers: even a non-reporting child runs Claude Auto and puts a remaining
// permission request to the person in the child's own session.
// Owner: daemon sessions on an external runtime (attended asks).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_answers_what_an_agents_session_asks_in_started_auto() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_asks.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    let session = client
        .request::<SessionNewQueried>(
            &on_claude_code(&sandbox, environment.clone(), Some(parent))
                .permission_mode(PermissionMode::Auto),
        )
        .await
        .expect("Claude accepts Auto with Bash")
        .session;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    prompt(&client, &session, "Go.", &environment).await;
    let approval = next_input(&mut follower).await;
    answer(&client, &session, &approval, InputAnswer::AllowOnce).await;
    let question = next_input(&mut follower).await;
    answer(&client, &session, &question, InputAnswer::Decline).await;
    let state = settled_job(&sandbox, &client, &session).await.state;
    let journal = fake_claude_journal(&sandbox);
    assert_eq!(
        (
            state,
            journaled(&journal, "session/set_mode", Part::Param("modeId")),
            journaled(&journal, "session/request_permission", Part::Reply),
        ),
        (
            JobState::Completed,
            vec![serde_json::json!("auto")],
            vec![serde_json::json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})],
        )
    );
}

// Covers: in a Claude Code session a person opened in Supervised, what the
// agent asks reaches the person as the session's input requests, answered
// with `rho/session/answer`: a tool call as an approval its agent asks,
// whose allow-for-session the agent hears as `allow_once` and which a later
// turn's same tool call then takes without asking, and an `AskUserQuestion`
// form as questions, whose answers go back as the form's content. A mode a
// person sets applies from the next turn, whose fence (Plan) rejects the
// tool call. Owner: daemon sessions on an external runtime (attended asks).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_answers_what_an_agents_session_asks() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_asks.json");
    sandbox.set_permission_mode("supervised");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    prompt(&client, &session, "Go.", &environment).await;
    let approval = next_input(&mut follower).await;
    answer(&client, &session, &approval, InputAnswer::AllowForSession).await;
    let question = next_input(&mut follower).await;
    let picked = [("question_0".to_owned(), vec!["Blue".to_owned()])].into();
    answer(
        &client,
        &session,
        &question,
        InputAnswer::Answers { answers: picked },
    )
    .await;
    let first = settled_job(&sandbox, &client, &session).await.state;
    prompt(&client, &session, "Again.", &environment).await;
    let again = settled_job(&sandbox, &client, &session).await.state;
    let planned = client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change: SessionChange::PermissionMode {
                mode: PermissionMode::Plan,
            },
        })
        .await
        .expect("the agent takes Plan")
        .options
        .permission_mode
        .current;
    prompt(&client, &session, "Plan it.", &environment).await;
    let in_plan = settled_job(&sandbox, &client, &session).await.state;
    let journal = fake_claude_journal(&sandbox);
    let questions = match &question.ask {
        Ask::Question(ask) => ask.questions.iter().map(|q| q.id.clone()).collect(),
        other => panic!("expected questions, saw {other:?}"),
    };

    assert_eq!(
        (
            (approval.ask, approval.tool_call),
            questions,
            [first, again, in_plan],
            planned,
            journaled(&journal, "session/set_mode", Part::Param("modeId")),
            journaled(&journal, "session/request_permission", Part::Reply),
            journaled(&journal, "elicitation/create", Part::Reply),
            journaled(&journal, "initialize", Part::Param("clientCapabilities"))
                .into_iter()
                .map(|capabilities| capabilities["elicitation"].clone())
                .collect::<Vec<_>>(),
        ),
        (
            (
                Ask::Approval(ApprovalAsk {
                    source: ApprovalSource::ExternalAgent {
                        runtime: "claude-cli".into(),
                    },
                    operation: Operation::AgentTool {
                        title: "`touch go`".into(),
                    },
                    reason: String::new(),
                }),
                Some(ToolCallId::new("toolu_bash_1")),
            ),
            vec!["question_0".to_owned(), "question_0_custom".to_owned()],
            [JobState::Completed; 3],
            PermissionMode::Plan,
            vec![
                serde_json::json!("default"),
                serde_json::json!("default"),
                serde_json::json!("plan"),
            ],
            vec![
                serde_json::json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}}),
                serde_json::json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}}),
                serde_json::json!({"outcome": {"outcome": "selected", "optionId": "reject"}}),
            ],
            vec![serde_json::json!({"action": "accept", "content": {"question_0": "Blue"}})],
            // The first turn asks for v2 first, which the v1 fake answers in
            // a process of its own; the daemon remembers, so later turns
            // initialize once.
            vec![serde_json::json!({"form": {}}); 4],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: an Antigravity session takes a permission mode and a model a
// person sets from its next turn on, as `session/set_mode` and the `model`
// option, and keeps both after a daemon restart reopens it, even once the
// config's mode is one the agent refuses (Supervised): the open checks the
// mode the session keeps, not the config's.
// Owner: daemon sessions on an external runtime (settings).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_session_keeps_the_mode_and_model_a_person_sets() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session.json");
    sandbox.set_permission_mode("bypass");
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = new_agent_session(&sandbox, &client, environment.clone()).await;
    for change in [
        SessionChange::PermissionMode {
            mode: PermissionMode::Plan,
        },
        SessionChange::Model {
            model: ModelRef {
                provider: "antigravity".into(),
                model: "gemini-3.8-flash".into(),
            },
            auth: None,
            setup: false,
        },
    ] {
        client
            .request::<SessionConfigure>(&SessionConfigureParams {
                session: session.clone(),
                change,
            })
            .await
            .expect("the agent takes the change");
    }
    prompt(&client, &session, "Remember ZEBRA.", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    sandbox.set_permission_mode("supervised");
    let client = sandbox.start_daemon("tool-call").await;
    prompt(&client, &session, "Still there?", &environment).await;
    let reopened = settled_job(&sandbox, &client, &session).await.state;
    let journal = fake_antigravity_journal(&sandbox);

    assert_eq!(
        (
            reopened,
            journaled(&journal, "session/set_mode", Part::Param("modeId")),
            journaled(&journal, "session/set_config_option", Part::Param("value")),
        ),
        (
            JobState::Completed,
            vec![serde_json::json!("plan"); 2],
            vec![serde_json::json!("gemini-3.8-flash"); 2],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a Claude Code session runs its next turn on a model a person
// picks, which its agent's process for that turn starts on, and shows it.
// Owner: daemon sessions on an external runtime (settings).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_agents_next_turn_runs_on_the_model_a_person_picks() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_replies.json");
    sandbox.set_permission_mode("supervised");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    prompt(&client, &session, "First.", &environment).await;
    let first = settled_job(&sandbox, &client, &session).await.state;
    let shown = client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change: SessionChange::Model {
                model: ModelRef {
                    provider: "claude-code".into(),
                    model: "claude-next".into(),
                },
                auth: None,
                setup: false,
            },
        })
        .await
        .expect("the agent takes the model")
        .options
        .model
        .current
        .model;
    prompt(&client, &session, "Second.", &environment).await;
    let second = settled_job(&sandbox, &client, &session).await.state;
    let models =
        std::fs::read_to_string(fake_claude_journal(&sandbox).with_file_name(CLAUDE_MODELS))
            .unwrap_or_default();

    assert_eq!(
        (
            [first, second],
            shown.as_str(),
            models.lines().collect::<Vec<_>>()
        ),
        (
            [JobState::Completed; 2],
            "claude-next",
            // The first turn asks for v2 first, in a process of its own that
            // the v1 fake answers with v1; the daemon remembers, so the next
            // starts on v1.
            vec!["", "", "claude-next"]
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a person's choice of Claude Code and one of its models for the
// sessions a session starts opens such a session, whose `new` names no
// runtime, on Claude Code and that model; a `new` naming rho's runtime, or
// a model of rho's, still opens on rho's loop, and the session it opens
// keeps the choice, so one it starts runs on Claude Code; on a client
// whose machine lacks the Claude adapter the start is refused rather than
// opened on rho's loop; and a `new` naming only an agent that reports to
// its starter opens on Claude Code and that model too, unless it names
// rho's runtime.
// Owner: daemon sessions other sessions start (sessions/new.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_session_runs_on_the_runtime_a_person_chose() {
    let sandbox = Sandbox::new();
    let found_claude = fake_claude_playing(&sandbox, "session_replies.json");
    let empty_bin = sandbox.workspace.parent().unwrap().join("empty-bin");
    std::fs::create_dir_all(&empty_bin).unwrap();
    let no_claude: ClientEnvironment = sandbox
        .client_environment()
        .into_iter()
        .filter(|(name, _)| name != "PATH")
        .chain([("PATH".to_owned(), empty_bin.display().to_string())])
        .collect();
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    let opus = ModelRef {
        provider: "claude-code".to_owned(),
        model: "opus".to_owned(),
    };
    let parents_model = client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: parent.clone(),
            change: SessionChange::StartedSessionRuntime {
                runtime: AgentRuntime::ClaudeCli,
                model: Some(opus.clone()),
            },
        })
        .await
        .expect("the daemon takes Claude Code's listed model")
        .options
        .model
        .current;
    // Opens a session `parent` starts, from `environment`, naming
    // `runtime`, `model` and `agent`: the session and the model it opened
    // on.
    let started = |parent: &SessionId,
                   environment: &ClientEnvironment,
                   runtime: Option<AgentRuntime>,
                   model: Option<&ModelRef>,
                   agent: Option<&str>| {
        let query = SessionNewQuery::new(
            SessionNewParams {
                cwd: sandbox.workspace.clone(),
                environment: environment.clone(),
                agent: agent.map(str::to_owned),
                setup: SessionSetup {
                    model: model.cloned().map(SetupModel::new),
                    ..SessionSetup::default()
                },
                parent: Some(parent.clone()),
                grant: None,
                worktree: false,
            },
            runtime,
        );
        let client = &client;
        async move {
            client
                .request::<SessionNewQueried>(&query)
                .await
                .map(|opened| (opened.session, opened.options.model.current))
                .map_err(|error| match error {
                    ClientError::Rpc { error, .. } => error.error_code(),
                    error => panic!("the open failed outside the protocol: {error}"),
                })
        }
    };
    let model_of = |opened: Result<(SessionId, ModelRef), _>| opened.map(|(_, model)| model);

    let on_chosen = started(
        &parent,
        &found_claude,
        /*runtime*/ None,
        /*model*/ None,
        /*agent*/ None,
    )
    .await;
    let (on_rho, on_rhos_model) =
        started(&parent, &found_claude, Some(AgentRuntime::Rho), None, None)
            .await
            .expect("a session on rho's loop opens");
    let started_by_rho = started(
        &on_rho,
        &found_claude,
        /*runtime*/ None,
        /*model*/ None,
        /*agent*/ None,
    )
    .await;
    let named_model = started(
        &parent,
        &found_claude,
        /*runtime*/ None,
        Some(&parents_model),
        /*agent*/ None,
    )
    .await;
    let without_claude = started(
        &parent, &no_claude, /*runtime*/ None, /*model*/ None, /*agent*/ None,
    )
    .await;
    let reporting = started(
        &parent,
        &found_claude,
        /*runtime*/ None,
        /*model*/ None,
        Some("pr-worker"),
    )
    .await;
    let reporting_on_rho = started(
        &parent,
        &found_claude,
        Some(AgentRuntime::Rho),
        /*model*/ None,
        Some("pr-worker"),
    )
    .await;

    assert_eq!(
        (
            model_of(on_chosen),
            on_rhos_model,
            model_of(started_by_rho),
            model_of(named_model),
            model_of(without_claude),
            model_of(reporting),
            model_of(reporting_on_rho),
        ),
        (
            Ok(opus.clone()),
            parents_model.clone(),
            Ok(opus.clone()),
            Ok(parents_model.clone()),
            Err(Some(ErrorCode::SessionOpenFailed)),
            Ok(opus),
            Ok(parents_model),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session on another runtime opens on the model its client names,
// even an explicit vendor default, over the choice for children and the
// machine default (in that order), and still runs on
// it after a daemon restart; a model of another provider is refused as
// `InvalidParams`, whether `runtime` or `agent` names the runtime, with no
// session saved and no worktree or branch added.
// Owner: daemon sessions on an external runtime (sessions/new.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_session_opens_on_the_model_its_client_names() {
    use super::git_repo::{git, init_repo};

    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_replies.json");
    sandbox.set_config(
        "bypass",
        r#"[runtime_defaults.claude-cli]
model = { provider = "claude-code", model = "haiku" }"#,
    );
    init_repo(&sandbox.workspace);
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let parent = sandbox.new_session(&client).await;
    let claudes = |model: &str| ModelRef {
        provider: "claude-code".to_owned(),
        model: model.to_owned(),
    };
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: parent.clone(),
            change: SessionChange::StartedSessionRuntime {
                runtime: AgentRuntime::ClaudeCli,
                model: Some(claudes("opus")),
            },
        })
        .await
        .expect("the daemon takes Claude Code's listed model");
    let naming = |model: ModelRef, parent: Option<SessionId>| {
        let mut query = on_claude_code(&sandbox, environment.clone(), parent);
        query.params.setup.model = Some(SetupModel::new(model));
        query
    };
    let open = |query: SessionNewQuery| {
        let client = &client;
        async move {
            client
                .request::<SessionNewQueried>(&query)
                .await
                .map(|opened| (opened.session, opened.options.model.current))
                .map_err(|error| match error {
                    ClientError::Rpc { error, .. } => error.error_code(),
                    error => panic!("the open failed outside the protocol: {error}"),
                })
        }
    };
    let left_behind = || {
        let sessions = walkdir(&sandbox.isolated.rho_home().join("sessions"))
            .into_iter()
            .filter(|path| path.file_name().is_some_and(|name| name == "session.jsonl"))
            .count();
        (
            sessions,
            git(&sandbox.workspace, &["worktree", "list", "--porcelain"]),
            git(&sandbox.workspace, &["branch", "--list"]),
        )
    };

    let before = left_behind();
    let anothers = ModelRef {
        provider: "anthropic".to_owned(),
        model: "claude-opus".to_owned(),
    };
    let mut by_runtime = naming(anothers, /*parent*/ None);
    by_runtime.params.worktree = true;
    let mut by_agent = by_runtime.clone();
    by_agent.runtime = None;
    by_agent.params.agent = Some("claude-cli".to_owned());
    let refused = [open(by_runtime).await, open(by_agent).await];
    assert_eq!(
        (refused, left_behind()),
        (
            [
                Err(Some(ErrorCode::InvalidParams)),
                Err(Some(ErrorCode::InvalidParams)),
            ],
            before,
        )
    );

    for (parent, expected) in [(None, "haiku"), (Some(parent.clone()), "opus")] {
        let (_, model) = open(on_claude_code(&sandbox, environment.clone(), parent))
            .await
            .unwrap();
        assert_eq!(model, claudes(expected));
    }
    let (_, vendor) = open(naming(claudes("default"), /*parent*/ None))
        .await
        .unwrap();
    assert_eq!(vendor, claudes("default"));
    let (_, persons) = open(naming(claudes("sonnet"), /*parent*/ None))
        .await
        .expect("a person's session opens on the model it names");
    let (session, started) = open(naming(claudes("sonnet"), Some(parent)))
        .await
        .expect("a started session opens on the model its `new` names");
    prompt(&client, &session, "First.", &environment).await;
    let first = settled_job(&sandbox, &client, &session).await.state;
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    prompt(&client, &session, "Second.", &environment).await;
    let reopened = settled_job(&sandbox, &client, &session).await.state;
    // One line per process of the agent; how many probe its ACP version
    // first is not this test's.
    let ran_on: std::collections::BTreeSet<String> =
        std::fs::read_to_string(fake_claude_journal(&sandbox).with_file_name(CLAUDE_MODELS))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect();

    assert_eq!(
        (persons, started, [first, reopened], ran_on),
        (
            claudes("sonnet"),
            claudes("sonnet"),
            [JobState::Completed; 2],
            ["sonnet".to_owned()].into(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a Claude Code session that a person's choice opened keeps a copy
// of that choice, so a session it starts, as its served `sessions` tool
// does by naming it as the parent, opens on the chosen runtime, model and
// mode too, also after a daemon restart, from the copy its folder keeps,
// whether the session is loaded again or not.
// Owner: daemon sessions other sessions start (acp_turns/started.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_session_hands_its_choice_to_the_sessions_it_starts() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_replies.json");
    sandbox.set_permission_mode("bypass");
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let parent = sandbox.new_session(&client).await;
    let opus = ModelRef {
        provider: "claude-code".to_owned(),
        model: "opus".to_owned(),
    };
    for change in [
        SessionChange::StartedSessionRuntime {
            runtime: AgentRuntime::ClaudeCli,
            model: Some(opus.clone()),
        },
        SessionChange::StartedSessionPermissionMode {
            mode: Some(PermissionMode::Plan),
        },
    ] {
        client
            .request::<SessionConfigure>(&SessionConfigureParams {
                session: parent.clone(),
                change,
            })
            .await
            .expect("the daemon takes the choice");
    }
    let (on_claude, ..) = open_started(&sandbox, &client, &environment, &parent).await;
    let (_, model, mode) = open_started(&sandbox, &client, &environment, &on_claude).await;
    let loaded = (model, mode);
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    let (_, model, mode) = open_started(&sandbox, &client, &environment, &on_claude).await;
    let unloaded = (model, mode);
    // As its agent would, during a turn of the session reopened.
    prompt(&client, &on_claude, "Hello", &environment).await;
    settled_job(&sandbox, &client, &on_claude).await;
    let (_, model, mode) = open_started(&sandbox, &client, &environment, &on_claude).await;
    let reloaded = (model, mode);

    let chosen = (opus, PermissionMode::Plan);
    assert_eq!(
        (loaded, unloaded, reloaded),
        (chosen.clone(), chosen.clone(), chosen),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Opens a session `parent` starts, from `environment`, naming nothing:
/// the session, and the model and mode it opened on.
async fn open_started(
    sandbox: &Sandbox,
    client: &Client,
    environment: &ClientEnvironment,
    parent: &SessionId,
) -> (SessionId, ModelRef, PermissionMode) {
    let query = SessionNewQuery::new(
        SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment: environment.clone(),
            agent: None,
            setup: SessionSetup::default(),
            parent: Some(parent.clone()),
            grant: None,
            worktree: false,
        },
        /*runtime*/ None,
    );
    let opened = client
        .request::<SessionNewQueried>(&query)
        .await
        .expect("the started session opens");
    (
        opened.session,
        opened.options.model.current,
        opened.options.permission_mode.current,
    )
}

// Covers: a Claude Code session, whose agent names none, is titled from
// its first prompt by rho's title agent, as a session of rho's is: its
// attached clients hear `title_changed`, and a later attach reports it.
// Owner: daemon sessions on an external runtime (titles).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_session_is_titled_from_its_first_prompt() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_replies.json");
    sandbox.set_permission_mode("supervised");
    let client = sandbox.start_titling_daemon("fixed").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut watcher, before) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    prompt(&client, &session, "First.", &environment).await;
    watcher
        .read_until(|event| matches!(event, SessionEvent::TitleChanged { .. }))
        .await;
    let state = settled_job(&sandbox, &client, &session).await.state;
    let (_, after) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    let title = "Fixture session title";
    assert_eq!(
        (
            before.title,
            watcher.events.last().map(|(_, event)| event.clone()),
            after.title,
            state,
        ),
        (
            None,
            Some(SessionEvent::TitleChanged {
                title: title.into()
            }),
            Some(title.into()),
            JobState::Completed,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: the runtime list says which runtimes the client's machine can
// run a session on, with why not, where each one's models come from,
// found on the client's `PATH`: here one with `agy` and no Claude adapter,
// which ship as a preview: Devin and Kiro, and the permission modes a person's
// new session on each takes, whether the machine runs it or not.
// Owner: daemon runtime list (runtimes.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_runtime_list_says_what_the_clients_machine_runs() {
    let sandbox = Sandbox::new();
    let found_agy = fake_antigravity_playing(&sandbox, "session.json");
    let only_agy = found_agy
        .into_iter()
        .map(|(name, value)| match name.as_str() {
            "PATH" => {
                let bin = value.split(':').next().unwrap().to_owned();
                (name, bin)
            }
            _ => (name, value),
        })
        .collect();
    let client = sandbox.start_daemon("tool-call").await;

    let listed = client
        .request::<RuntimeList>(&RuntimeListParams::new(only_agy))
        .await
        .unwrap();
    let shown: Vec<_> = listed
        .runtimes
        .into_iter()
        .map(|runtime| {
            let source = serde_json::to_value(&runtime.models).unwrap()["source"].clone();
            let default = match runtime.models {
                RuntimeModels::Static { default, .. } => Some(default),
                _ => None,
            };
            (
                runtime.runtime,
                runtime.unavailable.is_none(),
                source,
                default,
                runtime.preview,
                runtime.permission_modes,
            )
        })
        .collect();
    let all_but_auto = vec![
        PermissionMode::Plan,
        PermissionMode::Supervised,
        PermissionMode::AllowEdits,
        PermissionMode::Bypass,
    ];

    assert_eq!(
        shown,
        vec![
            (
                AgentRuntime::Rho,
                true,
                "model_list".into(),
                None,
                false,
                Some(all_but_auto)
            ),
            (
                AgentRuntime::ClaudeCli,
                false,
                "static".into(),
                Some(ModelRef {
                    provider: "claude-code".to_owned(),
                    model: "default".to_owned(),
                }),
                false,
                Some(vec![
                    PermissionMode::Plan,
                    PermissionMode::Supervised,
                    PermissionMode::Auto,
                    PermissionMode::Bypass
                ]),
            ),
            (
                AgentRuntime::Antigravity,
                true,
                "unlisted".into(),
                None,
                false,
                Some(vec![PermissionMode::Plan, PermissionMode::Bypass]),
            ),
            (
                AgentRuntime::Devin,
                false,
                "unlisted".into(),
                None,
                true,
                Some(vec![PermissionMode::Bypass]),
            ),
            (
                AgentRuntime::Kiro,
                false,
                "unlisted".into(),
                None,
                true,
                Some(vec![
                    PermissionMode::Plan,
                    PermissionMode::Supervised,
                    PermissionMode::Bypass
                ]),
            ),
        ]
    );
}

// Covers: the runtime list offers Auto on rho's loop only where a new
// session can ask for it, by the config as it is now: not without a
// permission classifier model, and once one is saved. A config that does
// not load hides no mode, so the open's refusal says why.
// Owner: daemon runtime list (sessions/runtime_modes.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_runtime_list_offers_auto_only_with_a_classifier() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let mut offered = Vec::new();
    for (config, tables) in [
        ("no classifier", ""),
        ("a classifier", super::sessions::CLASSIFIER),
        ("one that does not load", "[unclosed"),
    ] {
        sandbox.set_config("supervised", tables);
        let listed = client
            .request::<RuntimeList>(&RuntimeListParams::new(sandbox.client_environment()))
            .await
            .unwrap();
        let rho = listed
            .runtimes
            .into_iter()
            .find(|runtime| runtime.runtime == AgentRuntime::Rho)
            .unwrap();
        let modes = rho.permission_modes.unwrap();
        offered.push((config, modes.contains(&PermissionMode::Auto)));
    }

    assert_eq!(
        offered,
        [
            ("no classifier", false),
            ("a classifier", true),
            ("one that does not load", true),
        ]
    );
}

// Covers: a new session on a runtime whose program the client's machine
// lacks, asked for by `runtime` or by the runtime's built-in `agent`, is
// refused at once, with the reason the runtime list gives, and leaves no
// job, rather than opening and failing its first turn. The reason says the
// program was looked for on the PATH the client sent.
// Owner: daemon session open (sessions/new.rs), with runtimes.rs's reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_on_a_runtime_the_machine_lacks_is_refused() {
    let sandbox = Sandbox::new();
    let empty_bin = sandbox.workspace.parent().unwrap().join("empty-bin");
    std::fs::create_dir_all(&empty_bin).unwrap();
    let no_claude: ClientEnvironment = sandbox
        .client_environment()
        .into_iter()
        .filter(|(name, _)| name != "PATH")
        .chain([("PATH".to_owned(), empty_bin.display().to_string())])
        .collect();
    let client = sandbox.start_daemon("tool-call").await;
    let reasons: std::collections::HashMap<_, _> = client
        .request::<RuntimeList>(&RuntimeListParams::new(no_claude.clone()))
        .await
        .unwrap()
        .runtimes
        .into_iter()
        .filter_map(|runtime| Some((runtime.runtime, runtime.unavailable?)))
        .collect();
    // Each reason names the program and that it was looked for on the PATH
    // the client sent, which a desktop app's may lack where its user's
    // terminal has it.
    for (runtime, program) in [
        (AgentRuntime::ClaudeCli, "claude-agent-acp"),
        (AgentRuntime::Antigravity, "agy"),
        (AgentRuntime::Devin, "devin"),
        (AgentRuntime::Kiro, "kiro-cli"),
    ] {
        assert!(
            reasons.get(&runtime).is_some_and(|reason| {
                reason.contains(&format!("{program} not found on the PATH the client sent"))
            }),
            "{runtime:?}: {reasons:?}"
        );
    }
    let listed = reasons[&AgentRuntime::ClaudeCli].clone();

    let mut refused = Vec::new();
    for (runtime, agent) in [
        (Some(AgentRuntime::ClaudeCli), None),
        (None, Some("claude-cli".to_owned())),
    ] {
        let opening = SessionNewQuery::new(
            SessionNewParams {
                cwd: sandbox.workspace.clone(),
                environment: no_claude.clone(),
                agent,
                setup: SessionSetup::default(),
                parent: None,
                grant: None,
                worktree: false,
            },
            runtime,
        );
        let opened = client
            .request::<SessionNewQueried>(&opening)
            .await
            .map(drop)
            .map_err(|error| match error {
                ClientError::Rpc { error, .. } => (error.error_code(), error.message),
                error => panic!("the open failed outside the protocol: {error}"),
            });
        refused.push(opened);
    }
    let jobs = client
        .request::<JobList>(&JobListParams {})
        .await
        .unwrap()
        .jobs;

    let refusal = Err((
        Some(ErrorCode::SessionOpenFailed),
        format!("could not open session: {listed}"),
    ));
    assert_eq!(
        (refused, jobs.len()),
        (vec![refusal.clone(), refusal], 0),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: the runtime list offers to install Claude Code's adapter, with the
// command a person can run instead, exactly while it is missing. Once rho's
// own copy is there, a client whose PATH has Node.js may open a session on
// it, and one whose PATH has none is told so, with no install to offer, since
// another would not help.
// Owner: the runtime list (daemon_host/runtimes.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_runtime_list_offers_to_install_claude_codes_missing_adapter() {
    let sandbox = Sandbox::new();
    let root = sandbox.workspace.parent().unwrap();
    let program = |path: &Path| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        rho_tui_pty::write_program(path, "#!/bin/sh\nexit 0\n");
    };
    program(&root.join("node-bin/node"));
    let client_with = |bin: &str| -> ClientEnvironment {
        sandbox
            .client_environment()
            .into_iter()
            .filter(|(name, _)| name != "PATH")
            .chain([("PATH".to_owned(), root.join(bin).display().to_string())])
            .collect()
    };
    let client = sandbox.start_daemon("tool-call").await;
    let listed = async |bin: &str| {
        let claude = client
            .request::<RuntimeList>(&RuntimeListParams::new(client_with(bin)))
            .await
            .unwrap()
            .runtimes
            .into_iter()
            .find(|runtime| runtime.runtime == AgentRuntime::ClaudeCli)
            .unwrap();
        (
            claude.unavailable.is_none(),
            claude.install.map(|install| install.command),
        )
    };

    let missing = listed("node-bin").await;
    program(
        &sandbox
            .isolated
            .rho_home()
            .join("runtimes/claude-agent-acp/bin/claude-agent-acp"),
    );
    let installed = listed("node-bin").await;
    let without_node = listed("no-bin").await;
    let opened = client
        .request::<SessionNewQueried>(&on_claude_code(
            &sandbox,
            client_with("node-bin"),
            /*parent*/ None,
        ))
        .await;

    assert_eq!(
        (missing, installed, without_node),
        (
            (
                false,
                Some("npm install -g @agentclientprotocol/claude-agent-acp".to_owned())
            ),
            (true, None),
            (false, None),
        )
    );
    opened.expect("a session opens on rho's own copy");
}

/// How a daemon comes to know agy's models.
#[derive(Debug)]
enum LearnsAgyModels {
    /// A session on Antigravity runs a turn.
    Turn,
    /// A client asks for a full `rho/model/refresh`.
    Refresh,
}

// Covers: the runtime list offers Antigravity's models once agy has shown
// them, by a session's turn or by a full model refresh that asks agy, the
// default the one agy opened on; before either, unlisted.
// Owner: the agy model cache (antigravity_runtime/models.rs) and the refresh
// that probes it (daemon_host/models.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_runtime_list_offers_the_models_agy_last_showed() {
    let agy = |model: &str| ModelRef {
        provider: "antigravity".to_owned(),
        model: model.to_owned(),
    };
    let seen = RuntimeModels::LastSeen {
        models: vec![
            ModelChoice {
                model: agy("gemini-4-argon"),
                label: "Gemini 4 Argon".to_owned(),
                reasoning: None,
            },
            ModelChoice {
                model: agy("gemini-3.8-flash"),
                label: "Gemini 3.8 Flash".to_owned(),
                reasoning: None,
            },
        ],
        default: agy("gemini-4-argon"),
        // Seen at some time after the epoch.
        seen_at: 1,
    };
    for learns in [LearnsAgyModels::Turn, LearnsAgyModels::Refresh] {
        let sandbox = Sandbox::new();
        let environment = fake_antigravity_playing(&sandbox, "session.json");
        let client = sandbox.start_daemon("tool-call").await;
        let antigravity_models = || async {
            let listed = client
                .request::<RuntimeList>(&RuntimeListParams::new(environment.clone()))
                .await
                .unwrap();
            let models = listed
                .runtimes
                .into_iter()
                .find(|runtime| runtime.runtime == AgentRuntime::Antigravity)
                .unwrap()
                .models;
            // When it was seen is the daemon's clock's; that it was is ours.
            match models {
                RuntimeModels::LastSeen {
                    models,
                    default,
                    seen_at,
                } => RuntimeModels::LastSeen {
                    models,
                    default,
                    seen_at: u64::from(seen_at > 0),
                },
                other => other,
            }
        };

        let before = antigravity_models().await;
        match learns {
            LearnsAgyModels::Turn => {
                let session = new_agent_session(&sandbox, &client, environment.clone()).await;
                prompt(&client, &session, "Hello.", &environment).await;
                settled_job(&sandbox, &client, &session).await;
            }
            LearnsAgyModels::Refresh => {
                client
                    .request::<ModelRefresh>(&ModelRefreshParams {
                        environment: environment.clone(),
                        only: None,
                    })
                    .await
                    .unwrap();
            }
        }
        let after = antigravity_models().await;

        assert_eq!(
            (before, after),
            (RuntimeModels::Unlisted, seen.clone()),
            "{learns:?}, log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: ACP daemon sessions (Claude Code and Antigravity) forward image
// attachments to the ACP agent on both initial and resumed turns (including
// image-only prompts), stream them live as UserMessage content blocks, and
// replay the same image blocks after the session is reopened.
// Owner: daemon ACP sessions (acp_turns + engine_replay).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_acp_session_forwards_and_replays_image_prompts() {
    const PNG_BASE64: &str = "iVBORw0KGgo=";
    let image_block = || ContentBlock::Image {
        mime_type: "image/png".to_owned(),
        data: PNG_BASE64.to_owned(),
    };
    let turn_1 = vec![
        ContentBlock::Text {
            text: "What is in this image?".to_owned(),
        },
        image_block(),
    ];
    let turn_2 = vec![image_block()];

    for runtime in [AgentRuntime::ClaudeCli, AgentRuntime::Antigravity] {
        let sandbox = Sandbox::new();
        let (environment, journal_path) = match runtime {
            AgentRuntime::ClaudeCli => (
                fake_claude_playing(&sandbox, "session_replies.json"),
                fake_claude_journal(&sandbox),
            ),
            AgentRuntime::Antigravity => (
                fake_antigravity_playing(&sandbox, "session.json"),
                fake_antigravity_journal(&sandbox),
            ),
            _ => unreachable!(),
        };
        sandbox.set_permission_mode("bypass");
        let client = sandbox.start_daemon("tool-call").await;
        let session = match runtime {
            AgentRuntime::ClaudeCli => {
                new_claude_session(&sandbox, &client, environment.clone()).await
            }
            AgentRuntime::Antigravity => {
                new_agent_session(&sandbox, &client, environment.clone()).await
            }
            _ => unreachable!(),
        };
        let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

        for content in [&turn_1, &turn_2] {
            client
                .request::<SessionPrompt>(&SessionPromptParams {
                    author: rho_protocol::PromptAuthor::Person,
                    session: session.clone(),
                    content: content.clone(),
                    timeout_ms: None,
                    environment: environment.clone(),
                    idempotency_key: None,
                    grant: None,
                })
                .await
                .unwrap();
            live.read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
                .await;
            settled_job(&sandbox, &client, &session).await;
        }
        let live_events: Vec<SessionEvent> = live
            .leave()
            .await
            .into_iter()
            .map(|(_, event)| event)
            .collect();

        // Reattach from scratch (reset replay) to verify journal replay agrees
        // with the live stream on the image content blocks.
        let (mut replayed, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
        for _ in 0..attached.replay_events {
            replayed.read_until(|_| true).await;
        }
        let replay_events: Vec<SessionEvent> = replayed
            .leave()
            .await
            .into_iter()
            .map(|(_, event)| event)
            .collect();

        let user_contents = |events: &[SessionEvent]| -> Vec<Vec<ContentBlock>> {
            events
                .iter()
                .filter_map(|event| match event {
                    SessionEvent::UserMessage { content, .. } => Some(content.clone()),
                    _ => None,
                })
                .collect()
        };
        let agent_prompts = journaled(&journal_path, "session/prompt", Part::Param("prompt"));

        assert_eq!(
            (
                user_contents(&live_events),
                user_contents(&replay_events),
                agent_prompts,
            ),
            (
                vec![turn_1.clone(), turn_2.clone()],
                vec![turn_1.clone(), turn_2.clone()],
                vec![
                    serde_json::json!([
                        {"type": "text", "text": "What is in this image?"},
                        {"type": "image", "mimeType": "image/png", "data": PNG_BASE64},
                    ]),
                    serde_json::json!([
                        {"type": "image", "mimeType": "image/png", "data": PNG_BASE64},
                    ]),
                ],
            ),
            "runtime {runtime:?}, log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

#[path = "daemon_acp_commands.rs"]
mod commands;

#[path = "daemon_acp_instructions.rs"]
mod instructions;

#[path = "daemon_acp_tools.rs"]
mod tools;

#[path = "daemon_acp_mcp.rs"]
mod mcp;

#[path = "daemon_acp_budget.rs"]
mod budget;
