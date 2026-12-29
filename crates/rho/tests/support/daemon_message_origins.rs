//! Who wrote a session's user messages, through a real daemon: a message
//! one session sends another with its `sessions` tool reaches the
//! receiver's clients marked as the sender's, live and replayed, and its
//! model reads the sender on its copy.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionAttach, SessionRename},
    Client, ContentBlock, DaemonNotification, MessageOrigin, Notifications, SessionAttachParams,
    SessionEvent, SessionId, SessionRenameParams,
};
use serde_json::{json, Value};

use super::sessions::{settled_job, Sandbox, DEADLINE};

/// A user message as a client shows it: its text and who wrote it.
pub(super) type Shown = (String, Option<MessageOrigin>);

/// Reads `session`'s events from `notifications` until `done` takes one,
/// or, with `count`, the `count` events of a replay; the user messages
/// among them.
async fn user_messages(
    notifications: &mut Notifications,
    count: Option<u64>,
    done: impl Fn(&SessionEvent) -> bool,
) -> Vec<Shown> {
    let mut shown = Vec::new();
    let mut read = 0;
    while count.is_none_or(|count| read < count) {
        let notification = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon sends the session's next event")
            .expect("the connection stays open");
        let DaemonNotification::SessionEventEnvelope(envelope) = notification else {
            continue;
        };
        read += 1;
        if let SessionEvent::UserMessage { content, .. } = &envelope.params.event {
            let text = content
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            shown.push((text, envelope.origin.clone()));
        }
        if done(&envelope.params.event) {
            break;
        }
    }
    shown
}

/// Attaches to `session` on a new connection that reads origins; the
/// connection, and the user messages of the replay its reset sends.
pub(super) async fn replayed_user_messages(
    sandbox: &Sandbox,
    session: &SessionId,
) -> (Client, Notifications, Vec<Shown>) {
    let (client, notifications) = sandbox.connect_following().await;
    let mut notifications = notifications.with_session_event_envelopes();
    let attached = client
        .request::<SessionAttach>(&SessionAttachParams {
            session: session.clone(),
            after: None,
            environment: sandbox.client_environment(),
            setup: Default::default(),
        })
        .await
        .unwrap();
    let shown = user_messages(&mut notifications, Some(attached.replay_events), |_| false).await;
    (client, notifications, shown)
}

/// The text of each user message `session`'s file saved for its model, in
/// order.
fn model_copies(sandbox: &Sandbox, session: &SessionId) -> Vec<String> {
    sandbox
        .session_records(session)
        .iter()
        .flat_map(|record| {
            let transition = &record["transition"];
            transition["snapshot"]["history"]
                .as_array()
                .or_else(|| transition["delta"]["appended_history"].as_array())
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|message| {
            let blocks = message.get("User")?.as_array()?;
            Some(
                blocks
                    .iter()
                    .filter_map(|block| block["Text"].as_str())
                    .collect(),
            )
        })
        .collect()
}

/// A `sessions` tool call that sends `prompt` to `session` with `action`.
fn send(action: &str, session: &SessionId, prompt: &str) -> Value {
    json!({
        "id": format!("send-{action}"),
        "name": "sessions",
        "arguments": {"action": action, "session": session, "prompt": prompt},
    })
}

// Covers: a session's prompt to another, and its steer into the other's
// running turn, reach the receiver's clients as user messages marked as the
// sender's, live and on a later replay, while the person's own prompt
// carries no mark; the receiver's model reads each with the sender's
// session named on its own line under the time. Kills: session control
// sending no sender, the daemon dropping it on either path, or a replay
// showing another session's message as the person's.
// Owner: daemon message origins (`sessions/sent_by.rs`, session control).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn messages_a_session_sends_show_as_the_senders() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let receiver = sandbox.new_session(&client).await;
    let sender = sandbox.new_session(&client).await;
    let (_follower, mut live, replayed) = replayed_user_messages(&sandbox, &receiver).await;
    assert_eq!(replayed, Vec::new(), "a new session has no messages");

    let blocked = json!({
        "id": "blocked",
        "name": "bash",
        "arguments": {"command": "while [ ! -e go ]; do sleep 0.02; done; echo go"},
    });
    sandbox.prompt_tool_call(&client, &receiver, &blocked).await;
    let mut shown = user_messages(&mut live, None, |event| {
        matches!(event, SessionEvent::ToolCall(_))
    })
    .await;
    sandbox
        .prompt_tool_call(&client, &sender, &send("steer", &receiver, "use tabs"))
        .await;
    settled_job(&sandbox, &client, &sender).await;
    let rename = async |title: &str| {
        client
            .request::<SessionRename>(&SessionRenameParams {
                session: sender.clone(),
                title: title.to_owned(),
            })
            .await
            .unwrap();
    };
    rename("Reviewer").await;
    sandbox
        .prompt_tool_call(&client, &sender, &send("prompt", &receiver, "check CI"))
        .await;
    settled_job(&sandbox, &client, &sender).await;
    // A rename before delivery must not rewrite who sent the queued message.
    rename("Editor").await;
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    settled_job(&sandbox, &client, &receiver).await;
    sandbox
        .prompt_tool_call(&client, &sender, &send("prompt", &receiver, "ship it"))
        .await;
    settled_job(&sandbox, &client, &sender).await;
    settled_job(&sandbox, &client, &receiver).await;
    shown.extend(
        user_messages(&mut live, None, |event| {
            matches!(event, SessionEvent::UserMessage { content, .. }
                if content == &[ContentBlock::Text { text: "ship it".into() }])
        })
        .await,
    );
    let (_reader, _, replayed) = replayed_user_messages(&sandbox, &receiver).await;

    let origin = |title: Option<&str>| {
        Some(MessageOrigin::session(
            sender.clone(),
            title.map(str::to_owned),
        ))
    };
    let expected = vec![
        (blocked.to_string(), None),
        ("use tabs".to_owned(), origin(None)),
        ("check CI".to_owned(), origin(Some("Reviewer"))),
        ("ship it".to_owned(), origin(Some("Editor"))),
    ];
    let stamp = format!("[from session {sender}]");
    let read_by_model: Vec<Vec<String>> = model_copies(&sandbox, &receiver)
        .iter()
        .map(|text| text.lines().skip(1).map(str::to_owned).collect())
        .collect();
    assert_eq!(
        (shown, replayed, read_by_model),
        (
            expected.clone(),
            expected,
            vec![
                vec![blocked.to_string()],
                vec![stamp, "use tabs".to_owned()],
                vec![
                    format!("[from session {sender} (Reviewer)]"),
                    "check CI".to_owned()
                ],
                vec![
                    format!("[from session {sender} (Editor)]"),
                    "ship it".to_owned()
                ],
            ]
        ),
        "daemon log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
