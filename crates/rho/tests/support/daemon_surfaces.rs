//! A2UI surfaces through the real daemon: the `ui` tool shows one, clients
//! get its messages on the call, and what the user does on it reaches the
//! model.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{BotOpen, SessionAttachQueried, SessionCancel, SessionSurfaceAction},
    BotOpenParams, Client, DaemonNotification, IdleWake, JobState, PromptedBy, ReplayWindow, Seq,
    SessionAttachParams, SessionAttachQuery, SessionAttachResponse, SessionCancelParams,
    SessionEvent, SessionId, SessionSetup, SessionSurfaceActionParams, Surfaces, ToolCallId,
    ToolContent, ToolStatus,
};
use serde_json::{json, Value};

use super::sessions::{is_state, settled_job, Follower, Sandbox, DEADLINE, UNLOAD_SOON};

/// The provider id of the `ui` call every test here prompts.
const CALL: &str = "show";

/// A `ui` call that shows a confirmation on surface `merge`.
fn confirm(wait: bool) -> Value {
    json!({
        "id": CALL,
        "name": "ui",
        "arguments": {
            "express": r#"root = Column([Text("Merge?"), Button(Text("Merge"), action=Event("merge", {branch: "fix"}))])"#,
            "surface": "merge",
            "wait": wait,
        },
    })
}

/// The setup of a client that draws surfaces.
fn drawing() -> SessionSetup {
    SessionSetup {
        surfaces: Surfaces::Drawn,
        ..SessionSetup::default()
    }
}

/// Attaches to `session` as a client that draws surfaces.
async fn follow(sandbox: &Sandbox, session: &SessionId) -> (Follower, SessionAttachResponse) {
    Follower::attach_with_setup(sandbox, session, Vec::new(), None, drawing()).await
}

/// What `events` say of the `ui` call.
fn shown(events: &[(Seq, SessionEvent)]) -> (Option<ToolStatus>, Vec<ToolContent>) {
    shown_of(CALL, events)
}

/// What `events` say of call `id`: its latest status, and the content of
/// its latest update that carried any.
fn shown_of(id: &str, events: &[(Seq, SessionEvent)]) -> (Option<ToolStatus>, Vec<ToolContent>) {
    let call = ToolCallId::new(id);
    let updates = || {
        events.iter().filter_map(|(_, event)| match event {
            SessionEvent::ToolCall(update) if update.id == call => Some(update),
            _ => None,
        })
    };
    (
        updates().filter_map(|update| update.status).next_back(),
        updates()
            .filter_map(|update| update.content.clone())
            .next_back()
            .unwrap_or_default(),
    )
}

/// The surface among `content`.
fn surface(content: &[ToolContent]) -> Option<&ToolContent> {
    content
        .iter()
        .find(|content| matches!(content, ToolContent::Surface { .. }))
}

/// The text among `content`.
fn text(content: &[ToolContent]) -> String {
    content
        .iter()
        .filter_map(|content| match content {
            ToolContent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// Whether `event` gives the `ui` call status `status`.
fn call_is(status: ToolStatus) -> impl Fn(&SessionEvent) -> bool {
    move |event| {
        matches!(event, SessionEvent::ToolCall(update)
            if update.id == ToolCallId::new(CALL) && update.status == Some(status))
    }
}

/// A2UI's `action` message for the confirmation's button, whose id the
/// surface's `messages` give.
fn pressed(shown: &ToolContent) -> Value {
    let ToolContent::Surface { messages, .. } = shown else {
        panic!("expected a surface, got {shown:?}");
    };
    let button = messages[0]["createSurface"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|component| component["component"] == "Button")
        .unwrap()["id"]
        .clone();
    json!({
        "version": messages[0]["version"],
        "action": {
            "name": "merge",
            "surfaceId": "merge",
            "sourceComponentId": button,
            "timestamp": "2026-01-01T00:00:00Z",
            "context": {"branch": "fix"},
        },
    })
}

async fn act(client: &Client, session: &SessionId, action: Value) {
    client
        .request::<SessionSurfaceAction>(&SessionSurfaceActionParams {
            session: session.clone(),
            surface: "merge".to_owned(),
            action,
            data_model: None,
        })
        .await
        .unwrap();
}

// Covers: a block that does not compile must come back to the model as the
// call's error, and no client may be sent a surface for it
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_block_that_does_not_compile_is_the_calls_error_and_shows_nothing() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session_with_setup(&client, drawing()).await;
    let (mut follower, _) = follow(&sandbox, &session).await;
    let call = json!({
        "id": CALL,
        "name": "ui",
        "arguments": {"express": "root = Nope(\"x\")"},
    });
    let before = follower.events.len();

    sandbox.prompt_tool_call(&client, &session, &call).await;
    follower.read_until(is_state(JobState::Completed)).await;

    let (status, content) = shown(&follower.events);
    // The fixture answers with the tool result it read.
    let answer: String = follower.events[before..]
        .iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::AgentMessageChunk { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        (
            status,
            surface(&content),
            answer.starts_with("line 1, column 8: ")
        ),
        (Some(ToolStatus::Failed), None, true),
        "answer: {answer}"
    );
}

// Covers: the model must be able to read the Express notation, which the
// `ui` description leaves out to stay small: a call with `notation: true`
// returns it to the model and shows nothing
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notation_call_returns_the_notation_and_shows_nothing() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session_with_setup(&client, drawing()).await;
    let (mut follower, _) = follow(&sandbox, &session).await;
    let call = json!({"id": CALL, "name": "ui", "arguments": {"notation": true}});

    sandbox.prompt_tool_call(&client, &session, &call).await;
    follower.read_until(is_state(JobState::Completed)).await;

    let (status, content) = shown(&follower.events);
    // The fixture answers with the tool result it read.
    let answer: String = follower
        .events
        .iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::AgentMessageChunk { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        (status, surface(&content), answer.is_empty()),
        (Some(ToolStatus::Completed), None, false),
        "answer: {answer}"
    );
}

// Covers: a surface's messages are not saved, so a client that resets, and
// one that attaches once the daemon reloaded the session, must get them
// again from the saved call, the same as live
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_surface_reaches_clients_live_after_a_reset_and_after_a_reload() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let session = sandbox.new_session_with_setup(&client, drawing()).await;
    let (mut live, _) = follow(&sandbox, &session).await;

    sandbox
        .prompt_tool_call(&client, &session, &confirm(false))
        .await;
    live.read_until(is_state(JobState::Completed)).await;
    let (live_status, live_content) = shown(&live.events);
    let (mut reset, _) = follow(&sandbox, &session).await;
    reset.read_until(call_is(ToolStatus::Completed)).await;
    let (_, reset_content) = shown(&reset.events);
    drop((live, reset));
    sandbox.wait_unloaded(&session, 1).await;
    let (mut reloaded, _) = follow(&sandbox, &session).await;
    reloaded.read_until(call_is(ToolStatus::Completed)).await;
    let (_, replayed_content) = shown(&reloaded.events);

    let live_surface = surface(&live_content).cloned();
    assert_eq!(
        (
            live_status,
            matches!(&live_surface, Some(ToolContent::Surface { surface, .. }) if surface == "merge"),
            surface(&reset_content).cloned(),
            surface(&replayed_content).cloned(),
        ),
        (
            Some(ToolStatus::Completed),
            true,
            live_surface.clone(),
            live_surface
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a waiting call must show its surface while it runs, and return
// the action a client sends for it
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_call_returns_the_users_action() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session_with_setup(&client, drawing()).await;
    let (mut follower, _) = follow(&sandbox, &session).await;

    sandbox
        .prompt_tool_call(&client, &session, &confirm(true))
        .await;
    follower
        .read_until(|event| {
            matches!(event, SessionEvent::ToolCall(update)
                if update.status == Some(ToolStatus::InProgress)
                    && update.content.as_deref().is_some_and(|content| surface(content).is_some()))
        })
        .await;
    let (_, waiting) = shown(&follower.events);
    let action = pressed(surface(&waiting).unwrap());
    act(&client, &session, action.clone()).await;
    follower.read_until(call_is(ToolStatus::Completed)).await;

    let (_, content) = shown(&follower.events);
    assert_eq!(
        (
            serde_json::from_str::<Value>(&text(&content)).ok(),
            surface(&content),
        ),
        (Some(action["action"].clone()), surface(&waiting)),
    );
}

/// What Rho itself told the model of `session`, as the session saved it.
fn told(sandbox: &Sandbox, session: &SessionId) -> Vec<String> {
    let records = sandbox.session_records(session);
    let mut messages = Vec::new();
    for record in &records {
        let transition = &record["transition"];
        // The first save after a reopen is the whole history.
        if let Some(whole) = transition["snapshot"]["history"].as_array() {
            messages = whole.iter().collect();
        }
        let appended = transition["delta"]["appended_history"].as_array();
        messages.extend(appended.into_iter().flatten());
    }
    messages
        .into_iter()
        .filter_map(|message| message["BoundaryInput"][0]["Text"].as_str())
        .map(str::to_owned)
        .collect()
}

/// The surface actions among what the model was [`told`].
fn delivered_actions(told: &[String]) -> Vec<Value> {
    told.iter()
        .filter_map(|text| serde_json::from_str(text.rsplit_once("\n\n")?.1).ok())
        .collect()
}

// Covers: an action on a surface whose call returned must start a turn on
// an idle session that wakes for results, and reach the model there; the
// turn is the person's who acted, so a client alerts them when it ends
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_action_wakes_the_idle_session_with_the_action_for_the_model() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox
        .new_session_with_setup(
            &client,
            SessionSetup {
                idle_wake: IdleWake::Turn,
                ..drawing()
            },
        )
        .await;
    let (mut follower, _) = follow(&sandbox, &session).await;
    sandbox
        .prompt_tool_call(&client, &session, &confirm(false))
        .await;
    follower.read_until(is_state(JobState::Completed)).await;
    let (_, content) = shown(&follower.events);
    let action = pressed(surface(&content).unwrap());

    act(&client, &session, action.clone()).await;
    follower.read_until(is_state(JobState::Running)).await;
    follower.read_until(is_state(JobState::Completed)).await;

    let delivered = delivered_actions(&told(&sandbox, &session));
    let prompted_by = settled_job(&sandbox, &client, &session).await.prompted_by;
    assert_eq!(
        (delivered, prompted_by),
        (vec![action["action"].clone()], Some(PromptedBy::Person)),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: the bot's private chat, which the daemon opens itself, without the
// `ui` tool, also once it is reopened; a turn there held open on a surface; the
// bot reminded to answer after it showed one; an answer given after a restart
// lost
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bots_private_chat_shows_surfaces_and_never_waits_on_one() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let mut add = sandbox.rho("tool-call");
    let added = add.args(["bot", "add", "--name", "Pip"]).output().unwrap();
    assert!(added.status.success(), "{added:?}");
    let opened = client.request::<BotOpen>(&BotOpenParams::default()).await;
    let chat = opened.unwrap().session;
    let (mut follower, _) = follow(&sandbox, &chat).await;

    let mut waits = confirm(true);
    waits["id"] = json!("waits");
    sandbox.prompt_tool_call(&client, &chat, &waits).await;
    follower.read_until(is_state(JobState::Completed)).await;
    let (status, content) = shown_of("waits", &follower.events);
    assert_eq!(
        (status, surface(&content)),
        (Some(ToolStatus::Failed), None)
    );
    // Its owner saw nothing of that turn, and sees the next one's surface.
    assert_eq!(told(&sandbox, &chat).len(), 1);
    sandbox
        .prompt_tool_call(&client, &chat, &confirm(false))
        .await;
    follower.read_until(is_state(JobState::Running)).await;
    follower.read_until(is_state(JobState::Completed)).await;
    let (_, live) = shown(&follower.events);
    assert!(surface(&live).is_some(), "{live:?}");
    assert_eq!(told(&sandbox, &chat).len(), 1);

    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    let (mut follower, _) = follow(&sandbox, &chat).await;
    follower.read_until(call_is(ToolStatus::Completed)).await;
    let (_, replayed) = shown(&follower.events);
    assert_eq!(surface(&replayed), surface(&live));
    let action = pressed(surface(&replayed).unwrap());
    act(&client, &chat, action.clone()).await;
    follower.read_until(is_state(JobState::Running)).await;
    follower.read_until(is_state(JobState::Completed)).await;
    assert_eq!(
        delivered_actions(&told(&sandbox, &chat)),
        [action["action"].clone()],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a password the user typed into a form must not be saved with the
// row that says what they answered, nor sent to clients in it, live or in a
// replay; only the model's own message, which the form's event names it in,
// holds it
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_answers_row_never_holds_a_password() {
    const PASSWORD: &str = "hunter2";
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let session = sandbox.new_session_with_setup(&client, drawing()).await;
    let (mut follower, _) = follow(&sandbox, &session).await;
    let form = json!({
        "id": CALL,
        "name": "ui",
        "arguments": {
            "express": r#"root = Column([user, password, go])
user = TextField("User", $/login/user)
password = TextField("Password", $/login/password, variant="shortText")
go = Button(Text("Sign in"), action=Event("sign_in", {login: $/login}))"#,
            "surface": "merge",
        },
    });
    sandbox.prompt_tool_call(&client, &session, &form).await;
    follower.read_until(is_state(JobState::Completed)).await;
    drop(follower);
    sandbox.wait_unloaded(&session, 1).await;
    // Reopen a form saved before ui stopped accepting obscured fields.
    let path = sandbox.session_dir(&session).unwrap().join("session.jsonl");
    let saved = std::fs::read_to_string(&path).unwrap();
    std::fs::write(path, saved.replace("shortText", "obscured")).unwrap();
    let setup = SessionSetup {
        idle_wake: IdleWake::Turn,
        ..drawing()
    };
    let (mut follower, _) =
        Follower::attach_with_setup(&sandbox, &session, Vec::new(), None, setup).await;
    follower.read_until(call_is(ToolStatus::Completed)).await;

    let action = json!({
        "version": "1.0",
        "action": {
            "name": "sign_in",
            "surfaceId": "merge",
            "sourceComponentId": "go",
            "timestamp": "2026-01-01T00:00:00Z",
            "context": {"login": {"user": "ada", "password": PASSWORD}},
        },
    });
    act(&client, &session, action).await;
    follower.read_until(is_state(JobState::Running)).await;
    follower.read_until(is_state(JobState::Completed)).await;
    let (mut replayed, _) = follow(&sandbox, &session).await;
    replayed.read_until(is_state(JobState::Completed)).await;

    let cards = |follower: &Follower| -> Vec<(String, bool)> {
        let events = follower.events.iter();
        events
            .filter_map(|(_, event)| match event {
                SessionEvent::Card { title, .. } => {
                    let sent = serde_json::to_string(event).unwrap();
                    Some((title.clone(), sent.contains(PASSWORD)))
                }
                _ => None,
            })
            .collect()
    };
    let mut holders = Vec::new();
    for record in sandbox.session_records(&session) {
        strings_with(PASSWORD, &record, &mut holders);
    }
    let row = vec![("2 answers: ada, Password filled in".to_owned(), false)];
    assert_eq!((cards(&follower), cards(&replayed)), (row.clone(), row));
    assert!(
        holders.len() == 1 && holders[0].starts_with("The user acted on surface"),
        "{holders:?}"
    );
}

/// Adds the strings in `value` that hold `text`.
fn strings_with(text: &str, value: &Value, found: &mut Vec<String>) {
    match value {
        Value::String(string) if string.contains(text) => found.push(string.clone()),
        Value::Array(items) => items
            .iter()
            .for_each(|item| strings_with(text, item, found)),
        Value::Object(members) => members
            .values()
            .for_each(|member| strings_with(text, member, found)),
        _ => {}
    }
}

// Covers: a client that never asked for surfaces, as every client built
// before them, must get a session whose model cannot show one
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_whose_client_did_not_ask_for_surfaces_has_no_ui_tool() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    sandbox
        .prompt_tool_call(&client, &session, &confirm(false))
        .await;
    follower.read_until(is_state(JobState::Completed)).await;

    let (status, content) = shown(&follower.events);
    assert_eq!(
        (status, surface(&content), text(&content)),
        (
            Some(ToolStatus::Failed),
            None,
            "tool is unavailable".to_owned()
        ),
    );
}

// Covers: a client that draws nothing may follow a loaded session that has
// the `ui` tool; a call that waits for the user there must be refused, not
// wait for an answer nobody can give
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_call_is_refused_while_no_follower_draws_surfaces() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session_with_setup(&client, drawing()).await;
    let (drawer, _) = follow(&sandbox, &session).await;
    drawer.leave().await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    sandbox
        .prompt_tool_call(&client, &session, &confirm(true))
        .await;
    follower.read_until(call_is(ToolStatus::Failed)).await;

    let (status, content) = shown(&follower.events);
    assert_eq!(
        (status, surface(&content)),
        (Some(ToolStatus::Failed), None),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a reload shows surfaces again from the saved calls' arguments,
// so a call that showed nothing, here for want of a `ui` tool, must not
// show a surface once a client that draws them reopens the session
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_that_showed_nothing_shows_nothing_after_a_reload() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let session = sandbox.new_session(&client).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    sandbox
        .prompt_tool_call(&client, &session, &confirm(false))
        .await;
    live.read_until(is_state(JobState::Completed)).await;
    drop(live);
    sandbox.wait_unloaded(&session, 1).await;

    let (mut reloaded, _) = follow(&sandbox, &session).await;
    reloaded.read_until(call_is(ToolStatus::Failed)).await;

    let (_, content) = shown(&reloaded.events);
    assert_eq!(surface(&content), None);
}

// Covers: a waiting call whose turn is cancelled showed its surface, so
// the surface must stay on the call and come back after a reload, though
// the call failed
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_wait_keeps_its_surface_after_a_reload() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let session = sandbox.new_session_with_setup(&client, drawing()).await;
    let (mut live, _) = follow(&sandbox, &session).await;
    sandbox
        .prompt_tool_call(&client, &session, &confirm(true))
        .await;
    live.read_until(|event| {
        matches!(event, SessionEvent::ToolCall(update)
            if update.content.as_deref().is_some_and(|content| surface(content).is_some()))
    })
    .await;
    let waiting = surface(&shown(&live.events).1).cloned();

    client
        .request::<SessionCancel>(&SessionCancelParams {
            session: session.clone(),
        })
        .await
        .unwrap();
    live.read_until(is_state(JobState::Cancelled)).await;
    let (live_status, live_content) = shown(&live.events);
    drop(live);
    sandbox.wait_unloaded(&session, 1).await;
    let (mut reloaded, _) = follow(&sandbox, &session).await;
    reloaded.read_until(call_is(ToolStatus::Failed)).await;
    let (_, replayed_content) = shown(&reloaded.events);

    assert_eq!(
        (
            waiting.is_some(),
            live_status,
            surface(&live_content).cloned(),
            surface(&replayed_content).cloned(),
        ),
        (true, Some(ToolStatus::Failed), waiting.clone(), waiting),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a client that a window cut off from a surface must get it whole
// with the next live call that updates it, while a client beside it that
// has the surface gets the same call as it was made
// Owner: daemon session feed, over the wire
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_update_builds_the_surface_for_the_client_a_window_cut_off() {
    let ui = |id: &str, surface: &str, express: &str| json!({"id": id, "name": "ui", "arguments": {"surface": surface, "express": express}});
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session_with_setup(&client, drawing()).await;
    let (mut uncut, _) = follow(&sandbox, &session).await;
    for call in [
        ui("make", "form", "root = Text($/n)\n$/n = 1"),
        ui("other", "other", "root = Text(\"other\")"),
    ] {
        sandbox.prompt_tool_call(&client, &session, &call).await;
        settled_job(&sandbox, &client, &session).await;
    }
    let (cut, mut notifications) = sandbox.connect_following().await;
    let query = SessionAttachQuery::new(SessionAttachParams {
        session: session.clone(),
        after: None,
        environment: sandbox.client_environment(),
        setup: drawing(),
    })
    .with_window(ReplayWindow::new(1));
    let attached = cut.request::<SessionAttachQueried>(&query).await.unwrap();

    let update = ui("update", "form", "$/n = 2");
    sandbox.prompt_tool_call(&client, &session, &update).await;
    let mut events = Vec::new();
    while shown_of("update", &events).0 != Some(ToolStatus::Completed) {
        let notification = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon sends the update")
            .expect("the connection stays open");
        if let DaemonNotification::SessionEvent(params) = notification {
            events.push((params.seq, params.event));
        }
    }
    uncut
        .read_until(|event| {
            matches!(event, SessionEvent::ToolCall(update)
                if update.id == ToolCallId::new("update")
                    && update.status == Some(ToolStatus::Completed))
        })
        .await;

    let kinds = |events: &[(Seq, SessionEvent)]| -> Vec<String> {
        let (_, content) = shown_of("update", events);
        let Some(ToolContent::Surface { messages, .. }) = surface(&content) else {
            panic!("expected a surface, got {content:?}");
        };
        let keys = messages.iter().flat_map(|m| m.as_object().unwrap().keys());
        keys.filter(|key| *key != "version").cloned().collect()
    };
    assert_eq!(
        (
            attached.earlier.is_some(),
            kinds(&events),
            kinds(&uncut.events)
        ),
        (
            true,
            ["deleteSurface", "createSurface", "updateDataModel"]
                .map(str::to_owned)
                .to_vec(),
            vec!["updateDataModel".to_owned()],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Every `ui` call `events` show a surface under, in the order they first
/// do: its id, its surface item and its latest status. A client takes one
/// surface from a call, the first it carries.
fn shown_calls(
    events: &[(Seq, SessionEvent)],
) -> Vec<(ToolCallId, ToolContent, Option<ToolStatus>)> {
    let mut calls: Vec<(ToolCallId, ToolContent, Option<ToolStatus>)> = Vec::new();
    for (_, event) in events {
        let SessionEvent::ToolCall(update) = event else {
            continue;
        };
        if let Some((_, _, status)) = calls.iter_mut().find(|(id, ..)| *id == update.id) {
            *status = update.status.or(*status);
        } else if let Some(shown) = update.content.as_deref().and_then(surface) {
            calls.push((update.id.clone(), shown.clone(), update.status));
        }
    }
    calls
}

// Covers: a `codemode` script's `ui` calls are not in the session's history,
// yet every surface they show must reach clients, each under a call of its
// own, and come back the same after a reset and a reload, where the user can
// still act on it: whether the script returned, failed, or was cancelled
// while one of its calls waited
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scripts_surfaces_reach_clients_live_after_a_reset_and_after_a_reload() {
    enum End {
        Returns,
        Fails,
        Cancelled,
    }
    let ui = |surface: &str, express: &str, wait: bool| {
        let wait = if wait { "True" } else { "False" };
        format!(
            "call_tool(\"ui\", {{\"surface\": \"{surface}\", \"express\": {}, \"wait\": {wait}}})\n",
            json!(express)
        )
    };
    let confirm = confirm(false)["arguments"]["express"]
        .as_str()
        .unwrap()
        .to_owned();
    let script = [
        ui("merge", &confirm, false),
        ui("side", r#"root = Text("first")"#, false),
        ui(
            "side",
            r#"surface("side", update=true)
root = Text("second")"#,
            false,
        ),
    ]
    .concat();
    for (case, end, last, status) in [
        ("returns", End::Returns, "", ToolStatus::Completed),
        ("fails", End::Fails, "fail(\"boom\")", ToolStatus::Failed),
        (
            "cancelled",
            End::Cancelled,
            &*ui("wait", &confirm, true),
            ToolStatus::Failed,
        ),
    ] {
        let sandbox = Sandbox::new();
        let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
        let session = sandbox.new_session_with_setup(&client, drawing()).await;
        let (mut live, _) = follow(&sandbox, &session).await;
        let call = json!({
            "id": CALL,
            "name": "codemode",
            "arguments": {"script": format!("{script}{last}")},
        });

        sandbox.prompt_tool_call(&client, &session, &call).await;
        let rests = match end {
            End::Returns | End::Fails => JobState::Completed,
            End::Cancelled => {
                live.read_until(|event| {
                    matches!(event, SessionEvent::ToolCall(update)
                        if update.status == Some(ToolStatus::InProgress)
                            && update.content.as_deref().is_some_and(|content| surface(content).is_some()))
                })
                .await;
                client
                    .request::<SessionCancel>(&SessionCancelParams {
                        session: session.clone(),
                    })
                    .await
                    .unwrap();
                JobState::Cancelled
            }
        };
        live.read_until(is_state(rests)).await;
        let live_calls = shown_calls(&live.events);
        let (mut reset, _) = follow(&sandbox, &session).await;
        reset.read_until(call_is(status)).await;
        let reset_calls = shown_calls(&reset.events);
        drop((live, reset));
        sandbox.wait_unloaded(&session, 1).await;
        let (mut reloaded, _) = follow(&sandbox, &session).await;
        reloaded.read_until(call_is(status)).await;
        let reloaded_calls = shown_calls(&reloaded.events);
        // Panics unless the session has the surface and its button.
        act(&client, &session, pressed(&live_calls[0].1)).await;

        let surfaces: Vec<_> = live_calls
            .iter()
            .map(|(id, content, status)| {
                let ToolContent::Surface { surface, .. } = content else {
                    unreachable!("shown_calls lists surfaces");
                };
                (id.as_str() != CALL, surface.as_str(), *status)
            })
            .collect();
        let shown = |surface| (true, surface, Some(ToolStatus::Completed));
        let mut expected = vec![shown("merge"), shown("side"), shown("side")];
        if matches!(end, End::Cancelled) {
            expected.push(shown("wait"));
        }
        assert_eq!(surfaces, expected, "{case}");
        assert_eq!(
            (&reset_calls, &reloaded_calls),
            (&live_calls, &live_calls),
            "{case}, log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a question left on a surface must show on the session's job once
// its turn ended, stay there while the session is unloaded and when a
// client that draws nothing reopens it, and go as the user answers it
// Owner: daemon session
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marked_question_stays_on_the_job_until_the_user_answers_it() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let session = sandbox.new_session_with_setup(&client, drawing()).await;
    let (mut live, _) = follow(&sandbox, &session).await;
    let ask = json!({
        "id": CALL,
        "name": "ui",
        "arguments": {
            "express": r#"root = Collapsible("Merge?", Text("It is green."), actions=[Button(Text("Merge"), action=Event("merge", {branch: "fix"}))], waits=true)"#,
            "surface": "merge",
        },
    });
    sandbox.prompt_tool_call(&client, &session, &ask).await;
    live.read_until(is_state(JobState::Completed)).await;
    let action = pressed(surface(&shown(&live.events).1).unwrap());
    let waiting = async || settled_job(&sandbox, &client, &session).await.waiting;

    let asked = waiting().await;
    drop(live);
    sandbox.wait_unloaded(&session, 1).await;
    let unloaded = waiting().await;
    let (undrawn, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let reopened_undrawn = waiting().await;
    drop(undrawn);
    sandbox.wait_unloaded(&session, 2).await;
    let (_drawn, _) = follow(&sandbox, &session).await;
    let reopened_drawn = waiting().await;
    act(&client, &session, action).await;
    let answered = waiting().await;

    assert_eq!(asked.map(|waiting| waiting.count), Some(1));
    assert_eq!(
        [unloaded, reopened_undrawn, reopened_drawn, answered],
        [asked, asked, asked, None],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
