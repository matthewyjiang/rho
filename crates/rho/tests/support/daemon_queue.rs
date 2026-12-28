//! A session's queue, through a real daemon: messages sent during a turn
//! run after it, wait after a cancel, and outlive a killed daemon.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionAttachQueried, SessionPromptQueried},
    Client, ContentBlock, DaemonNotification, IdempotencyKey, Notifications, QueuedMessage,
    SessionAttachParams, SessionAttachQuery, SessionEvent, SessionId, SessionPromptParams,
    SessionPromptQuery, SessionQueue, TurnId,
};

use super::sessions::{settled_job, Sandbox, DEADLINE};

/// Sends `session` the message `text` under itself as its key, to be kept
/// while a turn is under way: its turn, and whether it waits in the queue.
pub(super) async fn queue(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    text: &str,
) -> (TurnId, bool) {
    send(client, keyed(sandbox, session, text).queued()).await
}

/// Sends `query`: its turn, and whether it waits in the queue.
pub(super) async fn send(client: &Client, query: SessionPromptQuery) -> (TurnId, bool) {
    let answer = client
        .request::<SessionPromptQueried>(&query)
        .await
        .unwrap();
    (answer.response.turn, answer.queued)
}

/// The prompt `text` of `session`, under itself as its key.
pub(super) fn keyed(sandbox: &Sandbox, session: &SessionId, text: &str) -> SessionPromptQuery {
    SessionPromptQuery::new(SessionPromptParams {
        author: rho_protocol::PromptAuthor::Person,
        session: session.clone(),
        content: vec![ContentBlock::Text { text: text.into() }],
        timeout_ms: None,
        environment: sandbox.client_environment(),
        idempotency_key: Some(IdempotencyKey::new(text)),
        grant: None,
    })
}

/// What a client that attaches to `session` now is told: its queue, and the
/// text of each user message of its conversation.
pub(super) async fn attached(
    sandbox: &Sandbox,
    session: &SessionId,
) -> (Option<SessionQueue>, Vec<String>) {
    let (queue, events, _) = follow(sandbox, session, |attach| attach).await;
    let blocks = events.into_iter().flat_map(|event| match event {
        SessionEvent::UserMessage { content, .. } => content,
        _ => Vec::new(),
    });
    let texts = blocks.filter_map(|block| match block {
        ContentBlock::Text { text } => Some(text),
        _ => None,
    });
    (queue, texts.collect())
}

/// A client that attaches to `session` now, its request as `with` makes it:
/// the queue and the replay it gets, and what it goes on hearing.
async fn follow(
    sandbox: &Sandbox,
    session: &SessionId,
    with: impl FnOnce(SessionAttachQuery) -> SessionAttachQuery,
) -> (
    Option<SessionQueue>,
    Vec<SessionEvent>,
    (Client, Notifications),
) {
    let (client, mut notifications) = sandbox.connect_following().await;
    let params = SessionAttachParams {
        session: session.clone(),
        after: None,
        environment: sandbox.client_environment(),
        setup: Default::default(),
    };
    let answer = client
        .request::<SessionAttachQueried>(&with(params.into()))
        .await
        .unwrap();
    let mut events = Vec::new();
    for _ in 0..answer.response.replay_events {
        let replayed = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon sends the whole replay");
        let Some(DaemonNotification::SessionEvent(params)) = replayed else {
            panic!("expected a replayed event, got {replayed:?}");
        };
        events.push(params.event);
    }
    (answer.queue, events, (client, notifications))
}

pub(super) async fn queue_of(sandbox: &Sandbox, session: &SessionId) -> Option<SessionQueue> {
    attached(sandbox, session).await.0
}

/// The queue that holds `messages`, in order.
fn held(messages: &[(&TurnId, &str)]) -> Option<SessionQueue> {
    let messages = messages
        .iter()
        .map(|(turn, text)| {
            QueuedMessage::new(
                (*turn).clone(),
                *text,
                /*attachments*/ 0,
                /*from*/ None,
            )
        })
        .collect();
    Some(SessionQueue::new(
        /*held*/ true, messages, /*problem*/ None,
    ))
}

/// The text of each user message of `session`'s conversation, once the last
/// is `last` and its turn ended.
pub(super) async fn texts_up_to(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    last: &str,
) -> Vec<String> {
    let texts = sandbox
        .poll_until("the last message to run", async || {
            let (_, texts) = attached(sandbox, session).await;
            texts
                .last()
                .is_some_and(|text| text == last)
                .then_some(texts)
        })
        .await;
    settled_job(sandbox, client, session).await;
    texts
}

// Covers: a message sent with `queue` during a turn waits, answers the same
// turn when sent again, can be read, and runs by itself once the turn
// completed. After a cancel the messages are held in order, a removed one is
// gone, and a person's next message runs before them. Without `queue` a busy
// session refuses the prompt as before.
// Kills: running a message twice, dropping or running the queue on a cancel,
// or running it ahead of the message that releases it.
// Owner: daemon session queue (`sessions/queue`).
// Unix: the turns block in a shell command.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn messages_sent_during_a_turn_run_after_it_and_wait_after_a_cancel() {
    use rho_protocol::{
        methods::{SessionCancel, SessionQueueRead, SessionQueueRemove},
        DaemonFeature, ErrorCode, QueueRemoval, SessionCancelParams, SessionQueueMessageParams,
    };

    let blocked_until = |go: &str| {
        serde_json::json!({
            "id": go,
            "name": "bash",
            "arguments": {"command": format!("while [ ! -e {go} ]; do sleep 0.02; done")},
        })
    };
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let named = |turn: &TurnId| SessionQueueMessageParams::new(session.clone(), turn.clone());

    let (first_call, second_call) = (blocked_until("go-1"), blocked_until("go-2"));
    sandbox
        .prompt_tool_call(&client, &session, &first_call)
        .await;
    let refused = sandbox.prompt_text(&client, &session, "now").await;
    let sent = queue(&sandbox, &client, &session, "a").await;
    let sent_again = queue(&sandbox, &client, &session, "a").await;
    let read = client.request::<SessionQueueRead>(&named(&sent.0)).await;
    std::fs::write(sandbox.workspace.join("go-1"), "").unwrap();
    texts_up_to(&sandbox, &client, &session, "a").await;
    let removed_late = client.request::<SessionQueueRemove>(&named(&sent.0)).await;
    assert_eq!(
        (
            client
                .daemon_features()
                .contains(&DaemonFeature::PromptQueue),
            refused,
            sent.1,
            sent_again,
            read.unwrap().content,
            removed_late.unwrap().outcome,
            queue_of(&sandbox, &session).await,
        ),
        (
            true,
            Err(Some(ErrorCode::SessionBusy)),
            true,
            sent.clone(),
            vec![ContentBlock::Text { text: "a".into() }],
            QueueRemoval::Started,
            None,
        )
    );

    sandbox
        .prompt_tool_call(&client, &session, &second_call)
        .await;
    let (b, _) = queue(&sandbox, &client, &session, "b").await;
    let (c, _) = queue(&sandbox, &client, &session, "c").await;
    let (d, _) = queue(&sandbox, &client, &session, "d").await;
    let mut removals = Vec::new();
    for _ in 0..2 {
        let removed = client.request::<SessionQueueRemove>(&named(&d)).await;
        removals.push(removed.unwrap().outcome);
    }
    client
        .request::<SessionCancel>(&SessionCancelParams {
            session: session.clone(),
        })
        .await
        .unwrap();
    settled_job(&sandbox, &client, &session).await;
    let after_the_cancel = queue_of(&sandbox, &session).await;
    sandbox
        .prompt_text(&client, &session, "go on")
        .await
        .unwrap();
    let texts = texts_up_to(&sandbox, &client, &session, "c").await;

    let (first_call, second_call) = (first_call.to_string(), second_call.to_string());
    assert_eq!(
        (
            removals,
            after_the_cancel,
            texts.iter().map(String::as_str).collect::<Vec<_>>(),
            queue_of(&sandbox, &session).await,
        ),
        (
            vec![QueueRemoval::Removed, QueueRemoval::NotFound],
            held(&[(&b, "b"), (&c, "c")]),
            vec![&*first_call, "a", &*second_call, "go on", "b", "c"],
            None,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a daemon killed during a turn. The message under way is in the
// conversation and not in the queue; the one that waited is held, with
// nothing of it in the conversation. Sent again, the first does not run
// again, and the held one runs, once.
// Kills: answering a queued prompt before it is saved, and leaving a begun
// message in the queue.
// Owner: daemon session queue (`sessions/queue`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_message_outlives_a_killed_daemon_and_runs_once() {
    let sandbox = Sandbox::new();
    // The fixture holds the turn until the daemon dies.
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("delay"), &[]).await;
    let session = sandbox.new_session(&client).await;
    let running = queue(&sandbox, &client, &session, "hello").await;
    let waiting = queue(&sandbox, &client, &session, "later").await;
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();

    let client = sandbox.start_daemon("fixed").await;
    let after_the_kill = queue_of(&sandbox, &session).await;
    let texts_after_the_kill = texts_up_to(&sandbox, &client, &session, "hello").await;
    let first_again = queue(&sandbox, &client, &session, "hello").await;
    let after_the_first = queue_of(&sandbox, &session).await;
    let sent_again = [
        first_again,
        queue(&sandbox, &client, &session, "later").await,
    ];
    let texts = texts_up_to(&sandbox, &client, &session, "later").await;

    let only_later = held(&[(&waiting.0, "later")]);
    assert_eq!(
        (
            (running.1, waiting.1),
            (after_the_kill, after_the_first),
            texts_after_the_kill,
            sent_again,
            texts,
            queue_of(&sandbox, &session).await,
        ),
        (
            (false, true),
            (only_later.clone(), only_later),
            vec!["hello".to_owned()],
            [running.clone(), waiting.clone()],
            vec!["hello".to_owned(), "later".to_owned()],
            None,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a queue file this Rho can't read, as one a newer Rho saved. The
// session says so, with the path the messages are kept in, to the first
// person who opens it: a client that shows nothing leaves it to say, and the
// next daemon does not say it again.
// Kills: messages that are gone with only the log saying so.
// Owner: daemon session queue (`sessions/queue/aside.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_tells_once_that_its_queue_did_not_read() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("delay"), &[]).await;
    let session = sandbox.new_session(&client).await;
    queue(&sandbox, &client, &session, "hello").await;
    assert!(queue(&sandbox, &client, &session, "later").await.1);
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let queues = sandbox.isolated.rho_home().join("daemon").join("queues");
    let file = queues.join(format!("{session}.json"));
    let saved = std::fs::read_to_string(&file).unwrap();
    let newer = saved.replacen('{', r#"{"of_a_newer_rho":1,"#, 1);
    std::fs::write(&file, &newer).unwrap();

    let notices = |events: Vec<SessionEvent>| {
        let notices = events.into_iter().filter_map(|event| match event {
            SessionEvent::Notice { text } => Some(text),
            _ => None,
        });
        notices.collect::<Vec<_>>()
    };

    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    follow(&sandbox, &session, SessionAttachQuery::unattended).await;
    let (_, after_nobody, _) = follow(&sandbox, &session, SessionAttachQuery::unattended).await;
    let (_, _, (_person, mut hears)) = follow(&sandbox, &session, |attach| attach).await;
    let told = loop {
        let heard = tokio::time::timeout(DEADLINE, hears.recv()).await;
        let heard = heard.expect("the session tells of the file");
        if let DaemonNotification::SessionEvent(params) = heard.expect("it stays connected") {
            if let SessionEvent::Notice { text } = params.event {
                break text;
            }
        }
    };
    let (_, path) = told.split_once("kept in ").unwrap();
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    // What the first client of the next daemon was told, the second replays.
    let _client = sandbox.start_daemon("fixed").await;
    follow(&sandbox, &session, |attach| attach).await;
    let (_, after_told, _) = follow(&sandbox, &session, |attach| attach).await;

    assert_eq!(
        (
            notices(after_nobody),
            std::fs::read_to_string(path).unwrap(),
            notices(after_told)
        ),
        (vec![], newer, vec![]),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a permission mode chosen while a turn runs, which waits for its
// end, still applies before a message sent after it when the daemon dies or
// restarts meanwhile, though its client never sends it again.
// Kills: running the message with the rights its person took away.
// Owner: daemon session queue (`sessions/queue/settings.rs`).
// Unix: the turn blocks in a shell command.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mode_chosen_before_the_daemon_ended_applies_before_what_waits() {
    use rho_protocol::{
        methods::SessionConfigure, PermissionMode, SessionChange, SessionConfigureParams,
    };

    let writes = serde_json::json!({
        "id": "write",
        "name": "bash",
        "arguments": {"command": ": > written"},
    })
    .to_string();
    for killed in [true, false] {
        let sandbox = Sandbox::new();
        sandbox.set_permission_mode("bypass");
        let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
        let session = sandbox.new_session(&client).await;
        let blocks = serde_json::json!({
            "id": "wait",
            "name": "bash",
            "arguments": {"command": "while :; do sleep 0.02; done"},
        });
        sandbox.prompt_tool_call(&client, &session, &blocks).await;
        let plan = SessionConfigureParams {
            session: session.clone(),
            change: SessionChange::PermissionMode {
                mode: PermissionMode::Plan,
            },
        };
        // In this order on the connection, which the daemon keeps.
        let (configured, ()) = tokio::join!(client.request::<SessionConfigure>(&plan), async {
            assert!(queue(&sandbox, &client, &session, &writes).await.1);
            if killed {
                daemon.kill().unwrap();
                daemon.wait().unwrap();
            } else {
                let mut restart = sandbox.rho("tool-call");
                assert!(restart
                    .args(["daemon", "restart"])
                    .status()
                    .unwrap()
                    .success());
            }
        });
        configured.unwrap_err();

        let client = match killed {
            true => sandbox.start_daemon("tool-call").await,
            false => sandbox.connect().await,
        };
        if killed {
            // Held: sent again, it runs.
            queue(&sandbox, &client, &session, &writes).await;
        }
        let texts = texts_up_to(&sandbox, &client, &session, &writes).await;
        settled_job(&sandbox, &client, &session).await;

        assert_eq!(
            (texts.len(), sandbox.workspace.join("written").exists()),
            (2, false),
            "killed: {killed}, log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}
