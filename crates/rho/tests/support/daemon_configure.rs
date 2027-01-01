//! Changing a daemon session's settings between its turns
//! (`rho/session/configure`), through the real binary and its socket: the
//! change answers with the session's options, reaches every attached client,
//! the next turn runs with it, one sent during a turn applies once the turn
//! ends, and it outlasts the daemon unloading the session.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        SessionAttach, SessionCancel, SessionConfigure, SessionDelete, SessionDetach, SessionNew,
    },
    Client, ClientError, CommandKind, DaemonNotification, ErrorCode, Notifications, PermissionMode,
    ReasoningLevel, ReasoningOptions, RpcError, SessionAttachParams, SessionCancelParams,
    SessionChange, SessionConfigureParams, SessionDeleteParams, SessionDetachParams, SessionEvent,
    SessionId, SessionNewParams, SessionOptions, SessionSetup, TurnOutcome,
};
use serde_json::Value;

use super::sessions::{settled_job, Sandbox, DEADLINE, UNLOAD_SOON};

/// Asks the daemon to apply `change` to `session`; the session's options
/// then, or the error that refused the change.
pub(super) async fn configure(
    client: &Client,
    session: &SessionId,
    change: SessionChange,
) -> Result<SessionOptions, RpcError> {
    client
        .request::<SessionConfigure>(&SessionConfigureParams {
            session: session.clone(),
            change,
        })
        .await
        .map(|response| response.options)
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => error,
            error => panic!("configure failed outside the protocol: {error}"),
        })
}

/// Reads `session`'s events until one satisfies `done`, and returns it.
async fn next_event<T>(
    notifications: &mut Notifications,
    session: &SessionId,
    mut done: impl FnMut(SessionEvent) -> Option<T>,
) -> T {
    loop {
        let notification = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon sends the session's next event")
            .expect("the connection stays open");
        let DaemonNotification::SessionEvent(params) = notification else {
            panic!("expected a session event, got {notification:?}");
        };
        assert_eq!(&params.session, session);
        if let Some(found) = done(params.event) {
            return found;
        }
    }
}

/// The options of the next options event.
pub(super) async fn next_options(
    notifications: &mut Notifications,
    session: &SessionId,
) -> SessionOptions {
    next_event(notifications, session, |event| match event {
        SessionEvent::OptionsChanged { options } => Some(*options),
        _ => None,
    })
    .await
}

/// The model request the `inspect` fixture answered the next turn with:
/// its answer, read up to the turn's end.
async fn next_request(notifications: &mut Notifications, session: &SessionId) -> Value {
    let mut answer = String::new();
    next_event(notifications, session, |event| match event {
        SessionEvent::AgentMessageChunk { text, .. } => {
            answer.push_str(&text);
            None
        }
        SessionEvent::TurnEnded { .. } => Some(()),
        _ => None,
    })
    .await;
    serde_json::from_str(&answer).unwrap_or_else(|error| panic!("{error}: {answer}"))
}

/// The reasoning level a model request asked for, and whether it offered
/// the model `exit_plan_mode`, which only plan mode does.
fn reasoning_and_plan_exit(request: &Value) -> (String, bool) {
    let offers_plan_exit = request["tools"]
        .as_array()
        .expect("the request lists its tools")
        .iter()
        .any(|tool| tool["name"] == "exit_plan_mode");
    let reasoning = request["reasoning"].as_str().expect("the request's level");
    (reasoning.to_owned(), offers_plan_exit)
}

// Covers: a built-in lead starts at the configured reasoning level and accepts a session choice.
// Owner: daemon session creation and configuration.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_uses_the_configured_reasoning_until_the_session_chooses_another() {
    let sandbox = Sandbox::new();
    let path = &sandbox.isolated.config_path;
    let mut config: toml_edit::DocumentMut =
        std::fs::read_to_string(path).unwrap().parse().unwrap();
    config["model"]["reasoning"] = toml_edit::value("medium");
    std::fs::write(path, config.to_string()).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let opened = client
        .request::<SessionNew>(&SessionNewParams {
            agent: Some("lead".into()),
            ..sandbox.new_session_params(sandbox.client_environment())
        })
        .await
        .unwrap();
    assert_eq!(
        opened.options.reasoning.unwrap().current,
        ReasoningLevel::Medium
    );

    let changed = configure(
        &client,
        &opened.session,
        SessionChange::Reasoning {
            level: ReasoningLevel::Low,
        },
    )
    .await
    .unwrap();
    assert_eq!(changed.reasoning.unwrap().current, ReasoningLevel::Low);
}

// Covers: a new session answers with its options, offering only commands
// the daemon runs; a permission-mode and a reasoning change each answer
// with the options as they are now, which an attached client receives as
// `options_changed`, and the next turn's model request runs with both. A
// change the session cannot take, or one this daemon does not know, is
// refused as invalid params and changes nothing (#1667, #1670).
// Owner: daemon session settings.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_reaches_attached_clients_and_the_next_turn() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("inspect").await;
    let opened = client
        .request::<SessionNew>(&SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment: sandbox.client_environment(),
            agent: None,
            setup: SessionSetup::default(),
            parent: None,
            grant: None,
            worktree: false,
        })
        .await
        .unwrap();
    let (session, before) = (opened.session, opened.options);
    // The built-ins the daemon runs, and agents, whichever the workspace
    // defines; no TUI command.
    let (agents, built_ins): (Vec<_>, Vec<_>) = before
        .commands
        .iter()
        .filter(|command| command.kind == CommandKind::Slash)
        .map(|command| command.name.as_str())
        .partition(|name| name.starts_with("agent:"));
    assert_eq!(
        built_ins,
        ["compact", "create-agent", "handoff", "init"],
        "agents: {agents:?}"
    );
    assert!(!agents.is_empty(), "the menu lists the workspace's agents");
    let (watcher, mut notifications) = sandbox.connect_following().await;
    let attached = watcher
        .request::<SessionAttach>(&SessionAttachParams {
            session: session.clone(),
            after: None,
            environment: sandbox.client_environment(),
            setup: SessionSetup::default(),
        })
        .await
        .unwrap();
    assert_eq!(attached.options, before);
    sandbox.prompt(&client, &session).await.unwrap();
    assert_eq!(
        reasoning_and_plan_exit(&next_request(&mut notifications, &session).await),
        ("medium".to_owned(), false),
        "the fixture config's settings, before any change"
    );

    let planned = configure(
        &client,
        &session,
        SessionChange::PermissionMode {
            mode: PermissionMode::Plan,
        },
    )
    .await;
    let mut expected = before.clone();
    expected.permission_mode.current = PermissionMode::Plan;
    assert_eq!(planned, Ok(expected.clone()));
    assert_eq!(next_options(&mut notifications, &session).await, expected);
    let reasoned = configure(
        &client,
        &session,
        SessionChange::Reasoning {
            level: ReasoningLevel::High,
        },
    )
    .await;
    expected.reasoning = Some(ReasoningOptions {
        current: ReasoningLevel::High,
        available: before
            .reasoning
            .clone()
            .expect("grok-fixture reasons")
            .available,
    });
    assert_eq!(reasoned, Ok(expected.clone()));
    assert_eq!(next_options(&mut notifications, &session).await, expected);

    let refused = [
        SessionChange::FastMode { enabled: true },
        SessionChange::PermissionMode {
            mode: PermissionMode::Unknown,
        },
    ];
    let mut errors = Vec::new();
    for change in refused {
        errors.push(configure(&client, &session, change).await);
    }
    assert_eq!(
        errors,
        [
            Err(RpcError::new(
                ErrorCode::InvalidParams,
                "fast mode is not available for xai/grok-fixture",
            )),
            Err(RpcError::new(
                ErrorCode::InvalidParams,
                "unknown permission mode"
            )),
        ]
    );

    sandbox.prompt(&client, &session).await.unwrap();
    assert_eq!(
        reasoning_and_plan_exit(&next_request(&mut notifications, &session).await),
        ("high".to_owned(), true),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

pub(super) fn with_xai_key(sandbox: &Sandbox) -> rho_protocol::ClientEnvironment {
    sandbox
        .isolated
        .command_env()
        .into_iter()
        .chain([("XAI_API_KEY".into(), "sk-test".into())])
        .collect()
}

// Covers: a model change that names an auth moves the session to it, as
// `--auth` asks, and one the model does not run on is invalid params and
// changes nothing.
// Owner: daemon session settings.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_change_runs_the_session_on_the_auth_it_names() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("inspect").await;
    // The session runs on `xai-oauth`; its client also holds an xAI key.
    let opened = client
        .request::<SessionNew>(&SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment: with_xai_key(&sandbox),
            agent: None,
            setup: SessionSetup::default(),
            parent: None,
            grant: None,
            worktree: false,
        })
        .await
        .unwrap();
    let on_auth = |auth: &str| SessionChange::Model {
        model: opened.options.model.current.clone(),
        auth: Some(auth.to_owned()),
        setup: false,
    };

    let refused = configure(&client, &opened.session, on_auth("codex")).await;
    let moved = configure(&client, &opened.session, on_auth("xai-api-key")).await;

    assert_eq!(
        (
            opened.options.model.auth.as_str(),
            refused,
            moved.map(|options| options.model.auth),
        ),
        (
            "xai-oauth",
            Err(RpcError::new(
                ErrorCode::InvalidParams,
                "model 'xai/grok-fixture' does not run on auth 'codex'",
            )),
            Ok("xai-api-key".to_owned()),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: switching models reports entering, changing and leaving a prompt
// file, but not staying on the default prompt.
// Owner: daemon session settings.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_switch_reports_only_prompt_file_transitions() {
    let sandbox = Sandbox::new();
    let prompts = sandbox.isolated.rho_home().join("model-prompts");
    std::fs::create_dir_all(&prompts).unwrap();
    for model in ["grok-4.5", "grok-4.6"] {
        std::fs::write(
            prompts.join(format!("{model}.md")),
            format!("---\nprovider: xai\nmodel: {model}\n---\nInstructions for {model}\n"),
        )
        .unwrap();
    }
    let client = sandbox.start_daemon("inspect").await;
    let session = sandbox
        .new_session_with_environment(&client, with_xai_key(&sandbox))
        .await;
    let (mut watcher, _) =
        super::sessions::Follower::attach(&sandbox, &session, vec![], None).await;
    for (model, notices) in [
        ("grok-4.7", 0),
        ("grok-4.5", 1),
        ("grok-4.6", 1),
        ("grok-4.7", 1),
    ] {
        let change = SessionChange::Model {
            model: rho_protocol::ModelRef {
                provider: "xai".into(),
                model: model.into(),
            },
            auth: Some("xai-api-key".into()),
            setup: false,
        };
        let options = configure(&client, &session, change).await.unwrap();
        assert_eq!(options.model.current.model, model);
        watcher
            .read_until(|event| {
                matches!(event, SessionEvent::OptionsChanged { options } if options.model.current.model == model)
            })
            .await;
        let reported = watcher
            .events
            .drain(..)
            .filter(|(_, event)| matches!(event, SessionEvent::Notice { .. }))
            .count();
        assert_eq!(reported, notices, "switch to {model}");
    }
}

// Covers: a change sent while a turn runs waits for the turn's end, then
// applies and answers, rather than being refused; a delete meanwhile sees
// the queued change; and a prompt sent once the turn ended starts a turn
// that clients see after the change (#1685). The order of a prompt and a
// change that both wait on the runtime is `configure_tests`'.
// Owner: daemon session settings.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_sent_during_a_turn_applies_at_its_end_before_the_next_turn() {
    #[derive(Debug, PartialEq)]
    enum Seen {
        Prompt,
        Options(Box<SessionOptions>),
    }
    let sandbox = Sandbox::new();
    // The fixture holds each turn until it is cancelled.
    let client = sandbox.start_daemon("delay").await;
    let session = sandbox.new_session(&client).await;
    let (watcher, mut notifications) = sandbox.connect_following().await;
    let before = watcher
        .request::<SessionAttach>(&SessionAttachParams {
            session: session.clone(),
            after: None,
            environment: sandbox.client_environment(),
            setup: SessionSetup::default(),
        })
        .await
        .unwrap()
        .options;
    sandbox.prompt(&client, &session).await.unwrap();

    let change = configure(
        &client,
        &session,
        SessionChange::PermissionMode {
            mode: PermissionMode::Plan,
        },
    );
    let delete = SessionDeleteParams {
        session: session.clone(),
        unless_attached: false,
        work: rho_protocol::DeleteWork::Refuse,
    };
    let turn_runs = RpcError::new(
        ErrorCode::SessionBusy,
        "the session has a turn in progress; delete it once the turn ends",
    );
    let change_queued = RpcError::new(
        ErrorCode::SessionBusy,
        "a change to the session's settings is queued or applying; delete it once the change has applied",
    );
    let race = async {
        // The delete is refused for the turn until the change queues behind
        // it, then for the change: the turn cannot end before the cancel.
        sandbox
            .poll_until("the change to queue behind the turn", async || {
                let error = match client.request::<SessionDelete>(&delete).await {
                    Err(ClientError::Rpc { error, .. }) => error,
                    other => panic!("the delete was not refused: {other:?}"),
                };
                if error == turn_runs {
                    None
                } else {
                    assert_eq!(error, change_queued);
                    Some(())
                }
            })
            .await;
        client
            .request::<SessionCancel>(&SessionCancelParams {
                session: session.clone(),
            })
            .await
            .unwrap();
        // The turn's end is told under the lock a prompt starts its turn
        // under, so the prompt after it finds no turn under way.
        let ended = next_event(&mut notifications, &session, |event| match event {
            SessionEvent::TurnEnded { outcome, .. } => Some(outcome),
            _ => None,
        })
        .await;
        assert_eq!(ended, TurnOutcome::Cancelled);
        sandbox.prompt(&client, &session).await.unwrap();
    };
    let (changed, ()) = tokio::join!(change, race);

    let mut expected = before;
    expected.permission_mode.current = PermissionMode::Plan;
    assert_eq!(changed, Ok(expected.clone()));
    let mut seen = Vec::new();
    next_event(&mut notifications, &session, |event| {
        seen.push(match event {
            SessionEvent::UserMessage { .. } => Seen::Prompt,
            SessionEvent::OptionsChanged { options } => Seen::Options(options),
            _ => return None,
        });
        seen.contains(&Seen::Prompt).then_some(())
    })
    .await;
    assert_eq!(seen, [Seen::Options(Box::new(expected)), Seen::Prompt]);
    client
        .request::<SessionCancel>(&SessionCancelParams { session })
        .await
        .unwrap();
}

// Covers: a change outlasts the daemon unloading the idle session, which
// it does on its own: the session a client reopens reports the change, and
// its next turn's model request runs with it, rather than the session
// silently going back to the config's settings (#1661, #1667, #1670).
// Owner: daemon session settings.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_outlasts_the_idle_unload() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with("inspect", &UNLOAD_SOON).await;
    let session = sandbox.new_session(&client).await;
    // Followed, so the unload keeps the session until the changes applied.
    let (watcher, _) = sandbox.connect_following().await;
    let attach = SessionAttachParams {
        session: session.clone(),
        after: None,
        environment: sandbox.client_environment(),
        setup: SessionSetup::default(),
    };
    watcher.request::<SessionAttach>(&attach).await.unwrap();
    // Saved, so the unload has a file to reopen.
    sandbox.prompt(&client, &session).await.unwrap();
    settled_job(&sandbox, &client, &session).await;
    configure(
        &client,
        &session,
        SessionChange::PermissionMode {
            mode: PermissionMode::Plan,
        },
    )
    .await
    .unwrap();
    let configured = configure(
        &client,
        &session,
        SessionChange::Reasoning {
            level: ReasoningLevel::High,
        },
    )
    .await
    .unwrap();
    watcher
        .request::<SessionDetach>(&SessionDetachParams {
            session: session.clone(),
        })
        .await
        .unwrap();
    sandbox.wait_unloaded(&session, /*times*/ 1).await;

    let (follower, mut notifications) = sandbox.connect_following().await;
    let reopened = follower.request::<SessionAttach>(&attach).await.unwrap();
    // The saved turn, replayed before anything new.
    let mut replayed = reopened.replay_events;
    if replayed > 0 {
        next_event(&mut notifications, &session, |_| {
            replayed -= 1;
            (replayed == 0).then_some(())
        })
        .await;
    }
    sandbox.prompt(&client, &session).await.unwrap();

    assert_eq!(reopened.options, configured);
    assert_eq!(
        reasoning_and_plan_exit(&next_request(&mut notifications, &session).await),
        ("high".to_owned(), true),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: missing Auto setup refuses a default just like a mode change,
// but does not block a Supervised override or a classifier saved later.
// Owner: daemon session settings.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_requires_a_classifier_even_as_the_default() {
    use rho_protocol::{methods::SessionNewQueried, SessionNewQuery};

    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("auto");
    let client = sandbox.start_daemon("inspect").await;
    let refused = sandbox
        .try_new_session(&client, sandbox.client_environment())
        .await
        .unwrap_err();
    let query = SessionNewQuery::from(sandbox.new_session_params(sandbox.client_environment()))
        .permission_mode(PermissionMode::Supervised);
    let opened = client.request::<SessionNewQueried>(&query).await.unwrap();
    assert_eq!(
        opened.options.permission_mode.current,
        PermissionMode::Supervised
    );
    let session = opened.session;
    let auto = SessionChange::PermissionMode {
        mode: PermissionMode::Auto,
    };
    let change = configure(&client, &session, auto.clone())
        .await
        .unwrap_err();
    assert_eq!(change.error_code(), Some(ErrorCode::InvalidParams));
    assert_eq!(
        refused,
        RpcError::new(
            ErrorCode::SessionOpenFailed,
            format!("could not open session: {}", change.message)
        )
    );

    sandbox.set_config("auto", super::sessions::CLASSIFIER);
    let options = configure(&client, &session, auto).await.unwrap();
    assert_eq!(options.permission_mode.current, PermissionMode::Auto);
}
