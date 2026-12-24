//! A session's queue, through a real daemon: messages sent during a turn
//! run after it, wait after a cancel, and outlive a killed daemon.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionAttachQueried, SessionPromptQueried},
    Client, ContentBlock, DaemonNotification, IdempotencyKey, QueuedMessage, SessionAttachParams,
    SessionEvent, SessionId, SessionPromptParams, SessionPromptQuery, SessionQueue, TurnId,
};

use super::sessions::{settled_job, Sandbox, DEADLINE};

/// Sends `session` the message `text` under itself as its key, to be kept
/// while a turn is under way: its turn, and whether it waits in the queue.
async fn queue(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    text: &str,
) -> (TurnId, bool) {
    let query = SessionPromptQuery::new(SessionPromptParams {
        author: rho_protocol::PromptAuthor::Person,
        session: session.clone(),
        content: vec![ContentBlock::Text { text: text.into() }],
        timeout_ms: None,
        environment: sandbox.client_environment(),
        idempotency_key: Some(IdempotencyKey::new(text)),
        grant: None,
    });
    let answer = client
        .request::<SessionPromptQueried>(&query.queued())
        .await
        .unwrap();
    (answer.response.turn, answer.queued)
}

/// What a client that attaches to `session` now is told: its queue, and the
/// text of each user message of its conversation.
async fn attached(sandbox: &Sandbox, session: &SessionId) -> (Option<SessionQueue>, Vec<String>) {
    let (client, mut notifications) = sandbox.connect_following().await;
    let params = SessionAttachParams {
        session: session.clone(),
        after: None,
        environment: sandbox.client_environment(),
        setup: Default::default(),
    };
    let answer = client
        .request::<SessionAttachQueried>(&params.into())
        .await
        .unwrap();
    let mut texts = Vec::new();
    for _ in 0..answer.response.replay_events {
        let replayed = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon sends the whole replay");
        let Some(DaemonNotification::SessionEvent(params)) = replayed else {
            panic!("expected a replayed event, got {replayed:?}");
        };
        if let SessionEvent::UserMessage { content, .. } = params.event {
            texts.extend(content.into_iter().filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text),
                _ => None,
            }));
        }
    }
    (answer.queue, texts)
}

async fn queue_of(sandbox: &Sandbox, session: &SessionId) -> Option<SessionQueue> {
    attached(sandbox, session).await.0
}

/// The queue that holds `messages`, in order.
fn held(messages: &[(&TurnId, &str)]) -> Option<SessionQueue> {
    let messages = messages
        .iter()
        .map(|(turn, text)| QueuedMessage::new((*turn).clone(), *text, 0, /*from*/ None))
        .collect();
    Some(SessionQueue::new(
        /*held*/ true, messages, /*problem*/ None,
    ))
}

/// The text of each user message of `session`'s conversation, once the last
/// is `last` and its turn ended.
async fn texts_up_to(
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
// nothing of it in the conversation. Sent again, neither runs or waits
// twice, and a person's next message runs before the held one, once.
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
    let sent_again = [
        queue(&sandbox, &client, &session, "hello").await,
        queue(&sandbox, &client, &session, "later").await,
    ];
    let after_sending_again = queue_of(&sandbox, &session).await;
    sandbox
        .prompt_text(&client, &session, "go on")
        .await
        .unwrap();
    let texts = texts_up_to(&sandbox, &client, &session, "later").await;

    let only_later = held(&[(&waiting.0, "later")]);
    assert_eq!(
        (
            (running.1, waiting.1),
            (after_the_kill, after_sending_again),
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
            vec!["hello".to_owned(), "go on".to_owned(), "later".to_owned()],
            None,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
