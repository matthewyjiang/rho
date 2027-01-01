//! A daemon session handed off from Rho's loop to an agent of another
//! runtime in place, through the real binary, the fixture provider, which
//! writes the summary, and a scripted `agy` or `devin`.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionConfigure, SessionListDetailed, SessionPrompt},
    AgentRuntime, ClientEnvironment, ClientError, ContentBlock, ContextHandoff, ErrorCode,
    HandoffSide, IdleWake, ModelRef, PermissionMode, PermissionModeChange,
    PermissionModeUnsupported, SessionChange, SessionConfigureParams, SessionEvent, SessionId,
    SessionListParams, SessionPromptParams, SessionSetup,
};

use super::{
    devin_sessions::{self, failed_turn, fake_devin, one_commit_unpushed, prompt_texts},
    git_repo::git,
    sessions::{
        fake_antigravity_journal, fake_antigravity_playing, settled_job, Follower, Sandbox, REPLY,
    },
};

/// An Antigravity model, as a session's options name it.
fn antigravity_model() -> ModelRef {
    ModelRef {
        provider: "antigravity".to_owned(),
        model: "gemini-3.8-flash".to_owned(),
    }
}

/// Asks `session` to switch to `model`.
async fn switch_to(
    client: &rho_protocol::Client,
    session: &SessionId,
    model: ModelRef,
) -> Result<rho_protocol::SessionConfigureResponse, ClientError> {
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change: SessionChange::Model {
                model,
                auth: None,
                setup: false,
            },
        })
        .await
}

/// A person's prompt `text` to `session`, from `environment`.
async fn prompt(
    client: &rho_protocol::Client,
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

/// Each `session/new`, `session/resume` and `session/set_mode` the scripted
/// agent heard, and the first text of each `session/prompt`, in order.
fn heard(journal: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(journal)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let entry: serde_json::Value = serde_json::from_str(line).ok()?;
            let request = entry.get("request")?;
            let method = request["method"].as_str()?;
            match method {
                "session/new" | "session/resume" => Some(method.to_owned()),
                "session/set_mode" => Some(format!("{method} {}", request["params"]["modeId"])),
                "session/prompt" => Some(format!(
                    "{method} {}",
                    request["params"]["prompt"][0]["text"]
                        .as_str()
                        .unwrap_or_default()
                )),
                _ => None,
            }
        })
        .collect()
}

/// What a client attaching to `session` replays: the prompts, the
/// agent's whole messages and each handoff.
async fn replayed(sandbox: &Sandbox, session: &SessionId) -> Vec<String> {
    let (mut follower, attached) = Follower::attach(sandbox, session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    let mut shown: Vec<String> = Vec::new();
    let mut in_message = false;
    for (_, event) in follower.leave().await {
        match event {
            SessionEvent::UserMessage { content, .. } => {
                in_message = false;
                shown.extend(content.iter().filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(format!("person: {text}")),
                    _ => None,
                }));
            }
            SessionEvent::AgentMessageChunk { text, .. } if in_message => {
                shown.last_mut().unwrap().push_str(&text);
            }
            SessionEvent::AgentMessageChunk { text, .. } => {
                in_message = true;
                shown.push(format!("agent: {text}"));
            }
            SessionEvent::Handoff { handoff, .. } => {
                in_message = false;
                shown.push(format!(
                    "handoff: {}",
                    serde_json::to_string(&handoff).unwrap()
                ));
            }
            _ => in_message = false,
        }
    }
    shown
}

/// The runtime `rho/session/list_detailed` lists `session` on.
async fn listed_engine(client: &rho_protocol::Client, session: &SessionId) -> Option<AgentRuntime> {
    client
        .request::<SessionListDetailed>(&SessionListParams::default())
        .await
        .unwrap()
        .sessions
        .into_iter()
        .find(|listed| listed.summary.session == *session)
        .and_then(|listed| listed.engine)
}

// Covers: a model of Antigravity's sent to a Rho session that answered
// hands the conversation off to Antigravity in place, under the same id:
// the handoff its clients replay names the mode the agent runs in instead
// of the session's (auto, which Antigravity can't run, becomes plan, never
// a looser one); the session lists on Antigravity; its first prompt on
// the agent starts the agent's own conversation from the summary Rho's
// model wrote, and later ones resume it, also after a daemon restart.
// Owner: daemon runtime switch (runtime_switch.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rho_session_hands_off_to_antigravity_in_place() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session.json");
    sandbox.set_config("auto", super::sessions::CLASSIFIER);
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let session = sandbox
        .new_session_with_environment(&client, environment.clone())
        .await;
    prompt(&client, &session, "Remember ZEBRA.", &environment).await;
    settled_job(&sandbox, &client, &session).await;

    let switched = switch_to(&client, &session, antigravity_model())
        .await
        .expect("the session switches");
    let listed = listed_engine(&client, &session).await;
    prompt(&client, &session, "What was it?", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    // Killed, as a crash would: the next daemon reopens it on the agent.
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("fixed").await;
    prompt(&client, &session, "Still there?", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    let shown = replayed(&sandbox, &session).await;

    let handoff = ContextHandoff::new(
        HandoffSide::new(
            AgentRuntime::Rho,
            Some(ModelRef {
                provider: "xai".to_owned(),
                model: "grok-fixture".to_owned(),
            }),
        ),
        HandoffSide::new(AgentRuntime::Antigravity, Some(antigravity_model())),
    )
    .with_permission_mode_change(PermissionModeChange::new(
        PermissionMode::Auto,
        PermissionMode::Plan,
    ))
    .with_summary(REPLY);
    let preamble =
        format!("<handoff_summary from=\"Rho · grok-fixture\">\n{REPLY}\n</handoff_summary>");
    assert_eq!(
        (
            switched.options.permission_mode.current,
            listed,
            heard(&fake_antigravity_journal(&sandbox)),
            shown,
        ),
        (
            PermissionMode::Plan,
            Some(AgentRuntime::Antigravity),
            vec![
                "session/new".to_owned(),
                r#"session/set_mode "plan""#.to_owned(),
                format!("session/prompt {preamble}\n\nWhat was it?"),
                "session/resume".to_owned(),
                r#"session/set_mode "plan""#.to_owned(),
                "session/prompt Still there?".to_owned(),
            ],
            vec![
                "person: Remember ZEBRA.".to_owned(),
                format!("agent: {REPLY}"),
                format!("handoff: {}", serde_json::to_string(&handoff).unwrap()),
                "person: What was it?".to_owned(),
                "agent: rho-antigravity-session-first".to_owned(),
                "person: Still there?".to_owned(),
                "agent: rho-antigravity-session-resumed".to_owned(),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a Rho session hands off to Devin as to any agent runtime: from
// a stricter mode than Bypass, the only one Devin runs, it is refused,
// typed with the modes Devin takes, and stays on Rho's loop; in Bypass it
// moves in place and lists on Devin; the first Devin turn still starts
// only once the workspace's branch is pushed, failing with what to push
// before any Devin process starts, and once pushed it starts Devin's own
// session with the summary Rho's model wrote ahead of the person's prompt,
// also when that prompt reads as a command. A command after it goes alone,
// and the next message carries what Devin can see of the workspace again.
// Owner: daemon runtime switch (runtime_switch.rs) with Devin runs
// (devin_runtime workspace).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rho_session_hands_off_to_devin_once_its_branch_is_pushed() {
    let sandbox = Sandbox::new();
    let environment = fake_devin(&sandbox);
    sandbox.set_config("auto", super::sessions::CLASSIFIER);
    one_commit_unpushed(&sandbox);
    let client = sandbox.start_daemon("fixed").await;
    let session = sandbox
        .new_session_with_environment(&client, environment.clone())
        .await;
    prompt(&client, &session, "Remember ZEBRA.", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    let model = ModelRef {
        provider: "devin".to_owned(),
        model: "devin-swe21-low".to_owned(),
    };

    let strict = match switch_to(&client, &session, model.clone()).await {
        Err(ClientError::Rpc { error, .. }) => (error.error_code(), error.data),
        other => panic!("the switch from auto was not refused: {other:?}"),
    };
    let stayed = listed_engine(&client, &session).await;
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change: SessionChange::PermissionMode {
                mode: PermissionMode::Bypass,
            },
        })
        .await
        .expect("the session takes bypass");
    let switched = switch_to(&client, &session, model.clone())
        .await
        .expect("the session switches");
    let listed = listed_engine(&client, &session).await;
    let refused = failed_turn(&sandbox, &client, &session, &environment, "Unpushed.").await;
    let devin_started = devin_sessions::journal(&sandbox).exists();
    git(&sandbox.workspace, &["push", "--quiet"]);
    for text in ["/ask Pushed.", "/ask Alone.", "Later."] {
        prompt(&client, &session, text, &environment).await;
        settled_job(&sandbox, &client, &session).await;
    }
    let summary =
        format!("<handoff_summary from=\"Rho · grok-fixture\">\n{REPLY}\n</handoff_summary>");

    assert_eq!(
        (
            strict,
            stayed,
            switched.options.permission_mode.current,
            listed,
            refused,
            devin_started,
            prompt_texts(&devin_sessions::journal(&sandbox))
                .iter()
                .map(|text| (
                    text.contains(&summary),
                    text.contains("<rho_run>\n"),
                    text.lines().last().unwrap_or_default().to_owned(),
                    text.lines().count() == 1,
                ))
                .collect::<Vec<_>>(),
        ),
        (
            (
                Some(ErrorCode::PermissionModeUnsupported),
                Some(
                    serde_json::to_value(PermissionModeUnsupported::new(
                        AgentRuntime::Devin,
                        PermissionMode::Auto,
                        vec![PermissionMode::Bypass],
                    ))
                    .unwrap()
                ),
            ),
            Some(AgentRuntime::Rho),
            PermissionMode::Bypass,
            Some(AgentRuntime::Devin),
            Some(devin_sessions::unpushed_main()),
            false,
            vec![
                (true, true, "/ask Pushed.".to_owned(), false),
                (false, false, "/ask Alone.".to_owned(), true),
                (false, true, "Later.".to_owned(), false),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a switch the agent could not run is refused before anything is
// handed off, as an open on such an agent is: one of a session that holds
// what the agent's runtime does not take, here an added directory, and one whose
// runtime's program is not on the session's `PATH`. The session stays on
// Rho's loop, where its next prompt runs.
// Owner: daemon runtime switch (runtime_switch.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switch_the_agent_could_not_run_is_refused() {
    let added = tempfile::tempdir().unwrap();
    let empty_bin = tempfile::tempdir().unwrap();
    let cases = [
        (
            "an added directory",
            vec![added.path().to_path_buf()],
            /*agy_on_path*/ true,
        ),
        ("no agy on the PATH", vec![], /*agy_on_path*/ false),
    ];
    for (name, additional_directories, agy_on_path) in cases {
        let sandbox = Sandbox::new();
        let with_agy = fake_antigravity_playing(&sandbox, "session.json");
        let environment: ClientEnvironment = if agy_on_path {
            with_agy
        } else {
            with_agy
                .into_iter()
                .filter(|(name, _)| name != "PATH")
                .chain([("PATH".to_owned(), empty_bin.path().display().to_string())])
                .collect()
        };
        let client = sandbox.start_daemon("fixed").await;
        let session = sandbox
            .new_session_with_setup(
                &client,
                SessionSetup {
                    additional_directories,
                    ..SessionSetup::default()
                },
            )
            .await;
        prompt(&client, &session, "Remember ZEBRA.", &environment).await;
        settled_job(&sandbox, &client, &session).await;

        let refused = match switch_to(&client, &session, antigravity_model()).await {
            Err(ClientError::Rpc { error, .. }) => error.error_code(),
            other => panic!("{name}: the switch was not refused: {other:?}"),
        };
        prompt(&client, &session, "Still on Rho?", &environment).await;
        settled_job(&sandbox, &client, &session).await;

        assert_eq!(
            (
                refused,
                listed_engine(&client, &session).await,
                replayed(&sandbox, &session).await
            ),
            (
                Some(ErrorCode::InvalidParams),
                Some(AgentRuntime::Rho),
                vec![
                    "person: Remember ZEBRA.".to_owned(),
                    format!("agent: {REPLY}"),
                    "person: Still on Rho?".to_owned(),
                    format!("agent: {REPLY}"),
                ],
            ),
            "{name}; log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a switch of a session whose background work is still running is
// refused before anything is handed off, since the agent it would move to
// could not hear of that work: the session stays on Rho's loop.
// Owner: daemon runtime switch (runtime_switch.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switch_while_background_work_runs_is_refused() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    // Its turn ends while the work runs, which a turn the daemon starts
    // would deliver.
    let setup = SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    let session = sandbox
        .try_new_session_with(&client, environment.clone(), setup)
        .await
        .unwrap();
    let start = serde_json::json!({
        "id": "server",
        "name": "process",
        "arguments": {"action": "start", "command": "sleep 30"},
    });
    prompt(&client, &session, &start.to_string(), &environment).await;
    settled_job(&sandbox, &client, &session).await;

    let refused = match switch_to(&client, &session, antigravity_model()).await {
        Err(ClientError::Rpc { error, .. }) => error.error_code(),
        other => panic!("the switch was not refused: {other:?}"),
    };

    assert_eq!(
        (refused, listed_engine(&client, &session).await),
        (Some(ErrorCode::InvalidParams), Some(AgentRuntime::Rho)),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
