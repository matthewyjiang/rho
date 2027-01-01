//! Messages a session's queue keeps for the turn under way to read, through a
//! real daemon: whatever becomes of the turn, its client or the daemon, each
//! is read once or given back once.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionCancel, SessionQueueRemove, SessionSteerQueried},
    Client, DaemonFeature, IdleWake, JobState, QueueRemoval, SessionCancelParams, SessionEvent,
    SessionId, SessionQueue, SessionQueueMessageParams, SessionSetup, SessionSteerParams,
    SessionSteerQuery, TurnId,
};

use super::{
    queue::{attached, keyed, queue, queue_of, send, texts_up_to},
    sessions::{is_state, settled_job, Follower, Sandbox},
};

/// A call that runs until the file `go` appears in the workspace. As a
/// message's text, the fixture makes it.
fn blocked_until(go: &str) -> serde_json::Value {
    serde_json::json!({
        "id": go,
        "name": "bash",
        "arguments": {"command": format!("while [ ! -e {go} ]; do sleep 0.02; done")},
    })
}

/// Sends `session` the message `text` for the turn under way to read.
async fn steer(sandbox: &Sandbox, client: &Client, session: &SessionId, text: &str) -> TurnId {
    let (turn, queued) = send(client, keyed(sandbox, session, text).steering()).await;
    assert!(queued, "{text} did not wait");
    turn
}

async fn remove(client: &Client, session: &SessionId, turn: &TurnId) -> QueueRemoval {
    let named = SessionQueueMessageParams::new(session.clone(), turn.clone());
    let removed = client.request::<SessionQueueRemove>(&named).await;
    removed.unwrap().outcome
}

/// What waits, as its text and whether the turn under way is to read it, and
/// whether it is held.
fn listed(queue: Option<SessionQueue>) -> Option<(bool, Vec<(String, bool)>)> {
    queue.map(|queue| {
        let messages = queue.messages.into_iter();
        let messages = messages.map(|message| (message.text, message.steer));
        (queue.held, messages.collect())
    })
}

fn waits(held: bool, messages: &[(&str, bool)]) -> Option<(bool, Vec<(String, bool)>)> {
    let messages = messages.iter();
    let messages = messages.map(|(text, steer)| ((*text).to_owned(), *steer));
    Some((held, messages.collect()))
}

/// A session whose turn makes `call`, once the call runs, and a client that
/// follows it.
async fn busy(
    sandbox: &Sandbox,
    client: &Client,
    call: &serde_json::Value,
) -> (SessionId, Follower) {
    let session = sandbox.new_session(client).await;
    let (mut live, _) = Follower::attach(sandbox, &session, Vec::new(), None).await;
    sandbox.prompt_tool_call(client, &session, call).await;
    live.read_until(|event| matches!(event, SessionEvent::ToolCall(_)))
        .await;
    (session, live)
}

// Covers: a message sent for the turn under way is listed for a client that
// attaches while it waits, before one sent earlier for a turn of its own. The
// turn reads it: it shows as the turn it is listed by, under the id a replay
// gives it, then leaves the list, and starts no turn. Sent again it answers with the turn that read
// it, and to remove it is too late. A steer sent as an older client does is
// not in the queue, so nobody but that client gives it back.
// Kills: running a message the turn read a second time, as its own turn or as
// its client sends it again, and a client that can't tell one already shown
// from one that waits.
// Owner: daemon session queue (`sessions/queue/joins.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_for_the_turn_under_way_waits_for_every_client_and_is_read_once() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let call = blocked_until("go");
    let (session, mut live) = busy(&sandbox, &client, &call).await;

    queue(&sandbox, &client, &session, "later").await;
    let read = steer(&sandbox, &client, &session, "use tabs").await;
    let older = SessionSteerQuery::new(
        SessionSteerParams {
            session: session.clone(),
            text: "older".to_owned(),
        },
        Vec::new(),
    );
    client.request::<SessionSteerQueried>(&older).await.unwrap();
    let while_it_waits = listed(queue_of(&sandbox, &session).await);
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    live.read_until(is_state(JobState::Completed)).await;
    let texts = texts_up_to(&sandbox, &client, &session, "later").await;
    let again = send(&client, keyed(&sandbox, &session, "use tabs").steering()).await;
    let removed = remove(&client, &session, &read).await;

    let events: Vec<_> = live.leave().await.into_iter().map(|(_, e)| e).collect();
    let shown_at = events.iter().position(|event| {
        matches!(event, SessionEvent::UserMessage { steer: Some(steer), content, .. }
            if steer.as_str() == read.as_str() && format!("{content:?}").contains("use tabs"))
    });
    let shown_at = shown_at.expect("the turn showed the message");
    let list = |event: &SessionEvent| match event {
        SessionEvent::Queue(queue) => Some(listed(Some((**queue).clone()))),
        _ => None,
    };
    let as_shown = events[..shown_at].iter().rev().find_map(list);
    let next = events[shown_at..].iter().find_map(list);
    let turn = events.iter().find_map(|event| match event {
        SessionEvent::State {
            turn: Some(turn), ..
        } => Some(turn.clone()),
        _ => None,
    });
    let SessionEvent::UserMessage { message, .. } = &events[shown_at] else {
        unreachable!()
    };
    let (mut replayed, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    replayed
        .read_until(
            |event| matches!(event, SessionEvent::UserMessage { message: id, .. } if id == message),
        )
        .await;

    assert_eq!(
        (
            client
                .daemon_features()
                .contains(&DaemonFeature::PromptSteers),
            while_it_waits,
            (as_shown, next),
            texts,
            Some(again),
            removed,
            queue_of(&sandbox, &session).await,
        ),
        (
            true,
            waits(false, &[("use tabs", true), ("later", false)]),
            (
                Some(waits(false, &[("use tabs", true), ("later", false)])),
                Some(waits(false, &[("later", false)])),
            ),
            vec![
                call.to_string(),
                "use tabs".to_owned(),
                "older".to_owned(),
                "later".to_owned()
            ],
            turn.map(|turn| (turn, false)),
            QueueRemoval::Started,
            None,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a message the running turn holds is taken back from it once, by
// any client, and that turn does not read it. A stop leaves the rest held for
// a client that connects only then, which takes them back once each; the
// person's next message brings none of them, and the one left for a turn of
// its own runs.
// Kills: a message given back that the turn reads all the same, one given to
// two clients, and one a stop loses with the client that sent it.
// Owner: daemon session queue (`sessions/queue/joins.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_for_the_turn_under_way_is_given_back_once() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let sender = sandbox.start_daemon("tool-call").await;
    let (call, second_call) = (blocked_until("go"), blocked_until("never"));
    let (session, live) = busy(&sandbox, &sender, &call).await;
    let other = sandbox.connect().await;

    let edited = steer(&sandbox, &sender, &session, "typo").await;
    let while_running = tokio::join!(
        remove(&sender, &session, &edited),
        remove(&other, &session, &edited)
    );
    // The turn reads this one, and makes its call.
    let second = second_call.to_string();
    steer(&sandbox, &sender, &session, &second).await;
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    sandbox
        .poll_until("the turn to read the second message", async || {
            queue_of(&sandbox, &session).await.is_none().then_some(())
        })
        .await;
    let unread = [
        steer(&sandbox, &sender, &session, "a").await,
        steer(&sandbox, &sender, &session, "b").await,
    ];
    queue(&sandbox, &sender, &session, "later").await;
    live.leave().await;
    drop(sender);
    other
        .request::<SessionCancel>(&SessionCancelParams {
            session: session.clone(),
        })
        .await
        .unwrap();
    settled_job(&sandbox, &other, &session).await;
    let after_the_stop = listed(queue_of(&sandbox, &session).await);
    let mut taken = Vec::new();
    for turn in unread.iter().chain(&unread) {
        taken.push(remove(&other, &session, turn).await);
    }
    sandbox
        .prompt_text(&other, &session, "go on")
        .await
        .unwrap();
    let texts = texts_up_to(&sandbox, &other, &session, "later").await;

    let (removed, gone) = (QueueRemoval::Removed, QueueRemoval::NotFound);
    assert!(
        while_running == (removed, gone) || while_running == (gone, removed),
        "{while_running:?}"
    );
    assert_eq!(
        (after_the_stop, taken, texts),
        (
            waits(true, &[("a", true), ("b", true), ("later", false)]),
            vec![removed, removed, gone, gone],
            vec![
                call.to_string(),
                second,
                "go on".to_owned(),
                "later".to_owned()
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a daemon killed during a turn. The message that turn read is in the
// conversation alone, also when the daemon died before it left the queue's
// file. The one it had not read is held, still marked as one for a turn under
// way, and the person's next message brings it in, once.
// Kills: reading a message before it is saved as read, and running one that
// was read again.
// Owner: daemon session queue (`sessions/queue/joins.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_killed_daemon_neither_loses_nor_repeats_a_message_for_its_turn() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let (call, second_call) = (blocked_until("go"), blocked_until("never"));
    let (session, live) = busy(&sandbox, &client, &call).await;

    let queues = sandbox.isolated.rho_home().join("daemon").join("queues");
    let file = queues.join(format!("{session}.json"));
    let saved =
        || -> serde_json::Value { serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap() };
    let second = second_call.to_string();
    steer(&sandbox, &client, &session, &second).await;
    let mut read_and_unread = saved();
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    sandbox
        // Once the conversation has it, not as soon as the turn shows it.
        .poll_until("the message to leave the queue's file", async || {
            (!file.exists()).then_some(())
        })
        .await;
    steer(&sandbox, &client, &session, "unread").await;
    drop((live, client));
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    // As the daemon leaves it when it dies between its two writes.
    let unread = saved()["messages"].as_array().unwrap().clone();
    let messages = read_and_unread["messages"].as_array_mut().unwrap();
    messages.extend(unread);
    std::fs::write(&file, read_and_unread.to_string()).unwrap();

    let client = sandbox.start_daemon("tool-call").await;
    let (queue, texts) = attached(&sandbox, &session).await;
    sandbox
        .prompt_text(&client, &session, "go on")
        .await
        .unwrap();
    let texts_after = texts_up_to(&sandbox, &client, &session, "unread").await;
    // Its shell outlived the daemon.
    std::fs::write(sandbox.workspace.join("never"), "").unwrap();

    let conversation = [call.to_string(), second];
    assert_eq!(
        (listed(queue), &texts, &texts_after[..2], &texts_after[2..]),
        (
            waits(true, &[("unread", true)]),
            &conversation.to_vec(),
            &conversation[..],
            &["go on".to_owned(), "unread".to_owned()][..],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a daemon that restarts during a turn, before the turn read a
// message sent for it. The client that attaches next is told that it waits,
// not held, the interrupted turn goes on, and the message is read once.
// Kills: a restart that holds the message, or loses what it was sent for.
// Owner: daemon session queue (`sessions/queue/joins.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_for_a_turn_a_restart_interrupts_is_read_after_it() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    // As a client that takes the turns the daemon starts, so the turn goes on.
    let taking_turns = || SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    let session = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    let (mut live, _) =
        Follower::attach_with_setup(&sandbox, &session, Vec::new(), None, taking_turns()).await;
    let call = blocked_until("never");
    sandbox.prompt_tool_call(&client, &session, &call).await;
    live.read_until(|event| matches!(event, SessionEvent::ToolCall(_)))
        .await;

    steer(&sandbox, &client, &session, "use tabs").await;
    drop((live, client));
    let restarted = sandbox
        .rho("tool-call")
        .args(["daemon", "restart"])
        .status()
        .unwrap();
    assert!(
        restarted.success(),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    let client = sandbox.connect().await;
    let (mut live, _) =
        Follower::attach_with_setup(&sandbox, &session, Vec::new(), None, taking_turns()).await;
    live.read_until(|event| {
        matches!(event, SessionEvent::UserMessage { content, .. }
            if format!("{content:?}").contains("use tabs"))
    })
    .await;
    let texts = texts_up_to(&sandbox, &client, &session, "use tabs").await;

    let texts: Vec<_> = texts.iter().filter(|text| *text == "use tabs").collect();
    let queues = live.events.iter().filter_map(|(_, event)| match event {
        SessionEvent::Queue(queue) => Some(queue.held),
        _ => None,
    });
    assert_eq!(
        (
            texts.len(),
            queues.collect::<Vec<_>>().contains(&true),
            queue_of(&sandbox, &session).await,
        ),
        (1, false, None),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

#[derive(Clone, Copy, Debug)]
enum Delivery {
    SendNow,
    Chat,
    Reaction,
}

impl Delivery {
    async fn session(self, sandbox: &Sandbox, client: &Client) -> SessionId {
        use rho_protocol::{methods::BotOpen, BotOpenParams};
        match self {
            Self::SendNow => {
                sandbox
                    .new_session_with_setup(
                        client,
                        SessionSetup {
                            idle_wake: IdleWake::Turn,
                            ..SessionSetup::default()
                        },
                    )
                    .await
            }
            Self::Chat | Self::Reaction => {
                let added = sandbox
                    .rho("tool-call")
                    .args(["bot", "add", "--name", "Pip"])
                    .output()
                    .unwrap();
                assert!(added.status.success(), "{added:?}");
                client
                    .request::<BotOpen>(&BotOpenParams::default())
                    .await
                    .unwrap()
                    .session
            }
        }
    }

    async fn deliver(
        self,
        sandbox: &Sandbox,
        client: &Client,
        live: &mut Follower,
    ) -> rho_protocol::SteerId {
        use rho_protocol::{
            methods::SessionQueueSendNow, PromptAbout, SearchLocation, SteerId, ToolCallId,
        };
        let session = live.session().clone();
        let text = "check the workspace";
        match self {
            Self::SendNow => {
                let read = steer(sandbox, client, &session, text).await;
                live.read_until(|event| {
                    matches!(event, SessionEvent::Queue(q) if q.messages.iter().any(|m| m.turn == read && m.can_send_now))
                }).await;
                let named = SessionQueueMessageParams::new(session, read.clone());
                let agent = sandbox.connect_as_agent().await;
                assert!(agent.request::<SessionQueueSendNow>(&named).await.is_err());
                let moved = client.request::<SessionQueueSendNow>(&named).await.unwrap();
                assert!(moved.requested);
                SteerId::new(read.as_str())
            }
            Self::Chat => {
                let query = SessionSteerQuery::new(
                    SessionSteerParams {
                        session,
                        text: text.into(),
                    },
                    Vec::new(),
                );
                client
                    .request::<SessionSteerQueried>(&query)
                    .await
                    .unwrap()
                    .id
            }
            Self::Reaction => {
                let target = SearchLocation::ToolCall {
                    id: ToolCallId::new("posted"),
                };
                let reaction = PromptAbout::reaction(target, "Check the workspace?", "👍");
                let query = keyed(sandbox, &session, text).steering().about(reaction);
                let (read, queued) = send(client, query).await;
                assert!(queued);
                SteerId::new(read.as_str())
            }
        }
    }
}

// Covers: the model acts on a steer in the same turn before the shell exits,
// then hears its end. A private chat needs no second request from the person.
// Owner: daemon queue and private chat hand-over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_now_leaves_the_command_running_while_the_turn_acts() {
    use rho_protocol::methods::SessionQueueSendNow;
    use serde_json::json;
    for delivery in [Delivery::SendNow, Delivery::Chat, Delivery::Reaction] {
        let sandbox = Sandbox::new();
        sandbox.set_permission_mode("bypass");
        let client = sandbox.start_daemon("tool-call").await;
        let session = delivery.session(&sandbox, &client).await;
        let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
        let dir = sandbox.workspace.display();
        let command = format!("cd '{dir}' && touch ready && while [ ! -e go ]; do sleep 0.02; done; echo finished; exit 3");
        let script = json!({"script": [
            [{"id": "first", "name": "bash", "arguments": {"command": command}}],
            [{"id": "next", "name": "bash", "arguments": {"command": format!("touch '{dir}/acted'")}}]
        ]});
        sandbox.prompt_tool_call(&client, &session, &script).await;
        sandbox
            .poll_until("the shell to start", async || {
                sandbox.workspace.join("ready").exists().then_some(())
            })
            .await;
        let read = delivery.deliver(&sandbox, &client, &mut live).await;
        live.read_until(is_state(JobState::Completed)).await;
        assert!(
            sandbox.workspace.join("acted").exists(),
            "{delivery:?}: {:?}",
            live.events
        );
        assert!(
            live.events.iter().any(|(_, event)| {
                matches!(event, SessionEvent::UserMessage { steer: Some(id), .. } if id == &read)
            }),
            "{delivery:?}: {:?}",
            live.events
        );
        if matches!(delivery, Delivery::SendNow) {
            let named = SessionQueueMessageParams::new(session.clone(), TurnId::new(read.as_str()));
            let late = client.request::<SessionQueueSendNow>(&named).await.unwrap();
            assert!(!late.requested);
        }
        std::fs::write(sandbox.workspace.join("go"), "").unwrap();
        sandbox
            .poll_until("the model to hear the shell exit", async || {
                sandbox
                    .session_records(&session)
                    .iter()
                    .any(|record| {
                        let row = record.to_string();
                        row.contains("[process notification]")
                            && row.contains(r#"\nexit_code: 3\n"#)
                    })
                    .then_some(())
            })
            .await;
    }
}
