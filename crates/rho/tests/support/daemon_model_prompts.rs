//! What a broken per-model prompt file in `~/.rho/model-prompts/` does to the
//! daemon's sessions, through the real binary and its socket: it stops the
//! sessions of the model it names, whichever way they open, and is a notice
//! to the others.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionAttach, SessionNew, SessionObserve},
    Client, ClientError, ErrorCode, ModelRef, RpcError, SessionAttachParams, SessionChange,
    SessionEvent, SessionId, SessionNewParams, SessionObserveParams, SessionSetup, SetupModel,
};

use super::{
    configure::{configure, with_xai_key},
    sessions::{Follower, Sandbox, UNLOAD_SOON},
};

/// Writes `file` for the fixture provider's `model`, naming it but with a
/// mode rho doesn't know.
fn break_prompt_of(sandbox: &Sandbox, file: &str, model: &str) {
    write_prompt(
        sandbox,
        file,
        &format!("---\nprovider: xai\nmodel: {model}\nmode: bad\n---\nbody\n"),
    );
}

fn write_prompt(sandbox: &Sandbox, file: &str, text: &str) {
    let folder = sandbox.isolated.rho_home().join("model-prompts");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(file), text).unwrap();
}

fn switch_to(model: &str) -> SessionChange {
    SessionChange::Model {
        model: ModelRef {
            provider: "xai".into(),
            model: model.into(),
        },
        auth: Some("xai-api-key".into()),
        setup: false,
    }
}

/// The model `session` runs on once `client` attached to it.
async fn attach(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
) -> Result<String, RpcError> {
    client
        .request::<SessionAttach>(&SessionAttachParams {
            session: session.clone(),
            after: None,
            environment: with_xai_key(sandbox),
            setup: SessionSetup::default(),
        })
        .await
        .map(|attached| attached.options.model.current.model)
        .map_err(|error| match error {
            ClientError::Rpc { error, .. } => error,
            error => panic!("the attach failed outside the protocol: {error}"),
        })
}

/// The notices of the follower's next turn, and the model request it
/// answered with.
async fn next_turn(sandbox: &Sandbox, client: &Client, follower: &mut Follower) -> Turn {
    follower.events.clear();
    sandbox.prompt(client, follower.session()).await.unwrap();
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let mut turn = Turn::default();
    for (_, event) in follower.events.drain(..) {
        match event {
            SessionEvent::Notice { text } => turn.notices.push(text),
            SessionEvent::AgentMessageChunk { text, .. } => turn.request.push_str(&text),
            _ => {}
        }
    }
    turn
}

#[derive(Default)]
struct Turn {
    notices: Vec<String>,
    request: String,
}

// Covers: files that are broken for another model, or name none, must let a
// session open and tell its person once, never its model.
// Owner: daemon session opening.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_opens_beside_broken_prompt_files_and_says_so_once() {
    let sandbox = Sandbox::new();
    break_prompt_of(&sandbox, "other-model.md", "grok-4.6");
    write_prompt(&sandbox, "no-model.md", "just notes");
    let client = sandbox.start_daemon("inspect").await;
    let session = sandbox.new_session(&client).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, vec![], None).await;

    let first = next_turn(&sandbox, &client, &mut follower).await;
    let second = next_turn(&sandbox, &client, &mut follower).await;

    let files = ["no-model.md", "other-model.md"];
    let named = |text: &str| files.iter().filter(|file| text.contains(*file)).count();
    let said: Vec<_> = first.notices.iter().map(|text| named(text)).collect();
    assert_eq!(said, [1, 1], "{:?}", first.notices);
    assert_eq!(second.notices, Vec::<String>::new());
    // Its history holds the first turn too.
    assert_eq!(named(&second.request), 0, "{}", second.request);
}

// Covers: a broken file stops a switch to its model, a new session on it,
// and the reopening of a session that runs on it, which must not come back
// on the config's model instead; a session on another model reopens even
// while the config's own model has a broken file, and is read even without
// the credentials to run.
// Owner: daemon session opening.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_prompt_file_stops_only_the_sessions_of_its_model() {
    let sandbox = Sandbox::new();
    break_prompt_of(&sandbox, "refused.md", "grok-4.6");
    let client = sandbox.start_daemon_with("inspect", &UNLOAD_SOON).await;
    let session = sandbox
        .new_session_with_environment(&client, with_xai_key(&sandbox))
        .await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, vec![], None).await;
    next_turn(&sandbox, &client, &mut follower).await;

    let switched = configure(&client, &session, switch_to("grok-4.6")).await;
    let refused = switched.unwrap_err();
    assert!(refused.message.contains("refused.md"), "{refused:?}");
    let kept = configure(&client, &session, switch_to("grok-4.5"))
        .await
        .unwrap();
    assert_eq!(kept.model.current.model, "grok-4.5");
    follower.leave().await;
    sandbox.wait_unloaded(&session, /*times*/ 1).await;

    // The config's model, which a reopened session starts from.
    break_prompt_of(&sandbox, "config-model.md", "grok-fixture");
    let refused = sandbox
        .try_new_session(&client, with_xai_key(&sandbox))
        .await
        .unwrap_err();
    assert!(refused.message.contains("config-model.md"), "{refused:?}");
    // Read without the key its model needs, which a run would.
    let read = client
        .request::<SessionObserve>(&SessionObserveParams {
            session: session.clone(),
            after: None,
        })
        .await;
    assert!(read.is_ok(), "{read:?}");
    let reader = sandbox.connect().await;
    assert_eq!(
        attach(&sandbox, &reader, &session).await,
        Ok("grok-4.5".to_owned()),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    drop(reader);
    sandbox.wait_unloaded(&session, /*times*/ 2).await;

    std::fs::remove_file(
        sandbox
            .isolated
            .rho_home()
            .join("model-prompts/config-model.md"),
    )
    .unwrap();
    break_prompt_of(&sandbox, "own.md", "grok-4.5");
    let refused = attach(&sandbox, &client, &session).await.unwrap_err();
    assert!(refused.message.contains("own.md"), "{refused:?}");
}

// Covers: a client that opens a session on a model whose prompt file is
// broken must get the same error whether or not the agent names a model of
// its own, since the TUI falls back by it; and the agent's own model, which
// the client's replaces, must not stop the session.
// Owner: daemon session opening.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clients_model_decides_which_broken_prompt_file_stops_its_new_session() {
    let sandbox = Sandbox::new();
    let agents = sandbox.isolated.rho_home().join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("pinned.md"),
        "---\nid: pinned\ndescription: Names its model\nprovider: xai\nmodel: grok-4.5\nauth: xai-api-key\n---\nbody\n",
    )
    .unwrap();
    let client = sandbox.start_daemon("inspect").await;
    let open = async |agent: Option<&str>| {
        let asked = ModelRef {
            provider: "xai".into(),
            model: "grok-4.6".into(),
        };
        client
            .request::<SessionNew>(&SessionNewParams {
                cwd: sandbox.workspace.clone(),
                environment: with_xai_key(&sandbox),
                agent: agent.map(Into::into),
                setup: SessionSetup {
                    model: Some(SetupModel::new(asked).with_auth("xai-api-key")),
                    ..SessionSetup::default()
                },
                parent: None,
                grant: None,
                worktree: false,
            })
            .await
            .map(|opened| opened.options.model.current.model)
            .map_err(|error| error.error_code())
    };

    break_prompt_of(&sandbox, "model.md", "grok-4.6");
    let refused = (open(None).await, open(Some("pinned")).await);
    break_prompt_of(&sandbox, "model.md", "grok-4.5");
    let replaced = open(Some("pinned")).await;

    let failed = || Err(Some(ErrorCode::SessionOpenFailed));
    assert_eq!(
        (refused, replaced),
        ((failed(), failed()), Ok("grok-4.6".to_owned())),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
