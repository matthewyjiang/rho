//! Daemon sessions an agent on an external runtime runs over ACP, through
//! the real binary and a scripted `agy`: one agent process per turn, each
//! turn after the first resuming the agent's own session.

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        JobList, SessionAnswer, SessionCancel, SessionConfigure, SessionFork, SessionNew,
        SessionPrompt,
    },
    ApprovalAsk, ApprovalSource, Ask, Client, ClientEnvironment, ClientError, ContentBlock,
    ErrorCode, InputAnswer, InputRequest, JobListParams, JobState, ModelRef, Operation,
    PermissionMode, SessionAnswerParams, SessionCancelParams, SessionChange,
    SessionConfigureParams, SessionEvent, SessionForkParams, SessionId, SessionNewParams,
    SessionPromptParams, SessionSetup, ToolCallId,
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

// Covers: what an agent's session cannot do is refused rather than
// silently ignored: a permission mode its runtime cannot enforce, and a
// fork, whose conversation the agent keeps.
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
                mode: PermissionMode::Supervised,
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

/// A daemon session `agent` runs, opened by a person from `environment`.
async fn new_session_of(
    sandbox: &Sandbox,
    client: &Client,
    agent: &str,
    environment: ClientEnvironment,
) -> SessionId {
    client
        .request::<SessionNew>(&SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment,
            agent: Some(agent.to_owned()),
            setup: SessionSetup::default(),
            parent: None,
            grant: None,
            worktree: false,
        })
        .await
        .expect("the agent's session opens")
        .session
}

/// The environment of a client whose `claude-agent-acp` plays `script`, a
/// file among the committed ones in `tests/fixtures/claude_acp`, signed
/// in, appending what it heard and answered to [`fake_claude_journal`];
/// `claude-asker` is among the sandbox's agents.
fn fake_claude_playing(sandbox: &Sandbox, script: &str) -> ClientEnvironment {
    use std::os::unix::fs::PermissionsExt;

    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude_acp");
    let agents = sandbox.isolated.rho_home().join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::copy(
        fixtures.join("claude-asker.md"),
        agents.join("claude-asker.md"),
    )
    .unwrap();
    let bin = sandbox.workspace.parent().unwrap().join("fake-claude-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let adapter = bin.join("claude-agent-acp");
    std::fs::write(
        &adapter,
        format!(
            "#!/bin/sh\nif [ \"${{1-}}\" = \"--cli\" ]; then printf '%s\\n' '{{\"loggedIn\":true}}'; exit 0; fi\nprintf '%s\\n' \"${{ANTHROPIC_MODEL-}}\" >> '{}'\nRHO_TUI_TEST_MODE=matrix exec '{}' __acp-fixture-agent --script '{}' --journal '{}'\n",
            bin.join(CLAUDE_MODELS).display(),
            env!("CARGO_BIN_EXE_rho"),
            fixtures.join(script).display(),
            fake_claude_journal(sandbox).display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&adapter, std::fs::Permissions::from_mode(0o755)).unwrap();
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
fn fake_claude_journal(sandbox: &Sandbox) -> std::path::PathBuf {
    sandbox
        .workspace
        .parent()
        .unwrap()
        .join("fake-claude-bin/journal.jsonl")
}

/// What [`journaled`] reads of each entry for a method.
#[derive(Clone, Copy)]
enum Part<'a> {
    /// The request's `params` at this field.
    Param(&'a str),
    /// The result the agent's reply carried.
    Reply,
}

/// What the scripted agent's journal shows of `method`, as `part` says.
fn journaled(journal: &Path, method: &str, part: Part<'_>) -> Vec<serde_json::Value> {
    std::fs::read_to_string(journal)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let entry: serde_json::Value = serde_json::from_str(line).unwrap();
            match (part, entry.get("request"), entry.get("reply")) {
                (Part::Param(field), Some(request), _) if request["method"] == method => {
                    Some(request["params"][field].clone())
                }
                (Part::Reply, _, Some(reply)) if reply["method"] == method => {
                    Some(reply["result"].clone())
                }
                _ => None,
            }
        })
        .collect()
}

/// The next input request `follower` sees open.
async fn next_input(follower: &mut Follower) -> InputRequest {
    follower
        .read_until(|event| matches!(event, SessionEvent::InputRequested { .. }))
        .await;
    match follower.events.last().map(|(_, event)| event) {
        Some(SessionEvent::InputRequested { request }) => (**request).clone(),
        other => panic!("expected an input request, saw {other:?}"),
    }
}

async fn answer(client: &Client, session: &SessionId, request: &InputRequest, answer: InputAnswer) {
    client
        .request::<SessionAnswer>(&SessionAnswerParams {
            session: session.clone(),
            request: request.id,
            answer,
        })
        .await
        .expect("the request takes the answer");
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
    let session = new_session_of(&sandbox, &client, "claude-asker", environment.clone()).await;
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
                    reason: "the agent asks before this tool call".into(),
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
            vec![serde_json::json!({"form": {}}); 3],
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
    let session = new_session_of(&sandbox, &client, "claude-asker", environment.clone()).await;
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
            vec!["", "claude-next"]
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
