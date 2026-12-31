use super::{
    permission::PermissionDecision,
    policy::SessionConfigChoice,
    scripted_agent::{Record, Script, ScriptedAgent, Signal, Step},
    session::run_on_channel,
    steering::Dialect,
    test_support::*,
    AcpSessionRequest,
};
use crate::{
    cli_runtime::parent_messages::{frame_parent_message, message_channel, ParentMessageSendError},
    run_artifacts::AttachmentEvent,
    subagent::RunState,
};
use agent_client_protocol::{
    v1::schema::{
        ContentChunk, CurrentModeUpdate, PermissionOption, PermissionOptionKind,
        SessionConfigOption, SessionConfigSelectOption, SessionUpdate, StopReason, ToolCall,
        ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
    },
    Channel, Error,
};
use pretty_assertions::assert_eq;
use rho_protocol::display::{ToolBody, ToolCard, ToolCardStatus, ToolFact, ToolFamily, ToolHeader};
use serde_json::json;
use std::sync::{Arc, Mutex};

fn update(update: SessionUpdate) -> Step {
    Step::Update {
        update: Box::new(update),
    }
}
fn text(text: &str) -> Step {
    update(SessionUpdate::AgentMessageChunk(ContentChunk::new(
        text.to_owned().into(),
    )))
}
fn stop() -> Step {
    Step::Stop {
        reason: StopReason::EndTurn,
    }
}
fn script(turns: Vec<Vec<Step>>) -> Script {
    Script {
        turns,
        ..Script::default()
    }
}

/// A select option `id` currently `current`, offering `values`.
fn select(id: &str, current: &str, values: &[&str]) -> SessionConfigOption {
    SessionConfigOption::select(
        id.to_owned(),
        id,
        current.to_owned(),
        values
            .iter()
            .map(|value| SessionConfigSelectOption::new(value.to_string(), *value))
            .collect::<Vec<_>>(),
    )
}

fn choice(id: &str, value: &str) -> SessionConfigChoice {
    SessionConfigChoice {
        id: id.to_owned().into(),
        value: value.to_owned().into(),
    }
}

async fn exercise(
    request: AcpSessionRequest,
    policy: TestPolicy,
    script: Script,
) -> Arc<Mutex<Record>> {
    let (client, agent) = Channel::duplex();
    let (fake, record, _signals) = ScriptedAgent::new(script);
    tokio::time::timeout(TEST_BUDGET, async {
        let (client, agent) =
            tokio::join!(run_on_channel(request, policy, client), fake.run(agent));
        client.unwrap();
        agent.unwrap();
    })
    .await
    .expect("ACP runtime/agent finished");
    record
}

// Covers: ACP success must preserve session metadata and final text, and write
// exactly one terminal event regardless of connection shutdown. `initialize`
// sends clientInfo and no filesystem or terminal capabilities.
// Owner: runtime artifact boundary (not renderer layout/chrome).
#[tokio::test]
async fn successful_turn_has_one_terminal_write() {
    let dir = tempfile::tempdir().unwrap();
    let record = exercise(
        request(dir.path(), None),
        TestPolicy::new(dir.path()),
        script(vec![vec![text("answer"), stop()]]),
    )
    .await;
    let (status, events) = read_artifacts(dir.path());
    assert_eq!(
        (
            status.state,
            status.runtime_session_id,
            status.result,
            status.turns,
            terminal_events(&events)
        ),
        (
            RunState::Ok,
            Some("scripted-session".into()),
            Some("answer".into()),
            1,
            vec![AttachmentEvent::Completed]
        )
    );
    // The method sequence is asserted end to end by the Antigravity PTY scenario;
    // here only the exact payloads. Rho names itself and claims no client
    // filesystem or terminal support.
    let record = record.lock().unwrap();
    assert_eq!(
        record.requests,
        [
            json!({"method":"initialize", "params":{
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": {"readTextFile": false, "writeTextFile": false},
                    "terminal": false,
                    "auth": {"terminal": false},
                },
                "clientInfo": {"name": "rho", "title": "Rho", "version": env!("RHO_APP_VERSION")},
            }}),
            json!({"method":"session/new", "params":{"cwd":dir.path(),"mcpServers":[]}}),
            json!({"method":"session/prompt", "params":{"sessionId":"scripted-session", "prompt":[{"type":"text", "text":"task"}]}}),
        ]
    );
}

// Covers: vendor select options (such as the model) reach the agent before
// the first prompt; an
// already-current option is not re-sent, judged by the latest option set (a
// change that moves another option makes it due again).
// Owner: ACP handshake. Unadvertised options fail in the setup table below.
#[tokio::test]
async fn session_parameters_reach_the_agent_before_the_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = TestPolicy::new(dir.path());
    policy.config = vec![
        choice("model", "fast"),
        choice("effort", "high"),
        choice("theme", "dark"),
    ];
    let record = exercise(
        request(dir.path(), None),
        policy,
        Script {
            config_options: vec![
                select("model", "slow", &["slow", "fast"]),
                select("effort", "high", &["low", "high"]),
                select("theme", "dark", &["dark", "light"]),
            ],
            // Switching the model resets effort.
            config_options_after_set: vec![
                select("model", "fast", &["slow", "fast"]),
                select("effort", "low", &["low", "high"]),
                select("theme", "dark", &["dark", "light"]),
            ],
            ..script(vec![vec![text("answer"), stop()]])
        },
    )
    .await;
    let requests = record.lock().unwrap().requests.clone();
    assert_eq!(
        requests[1..]
            .iter()
            .map(|request| (
                request["method"].clone(),
                request["params"]["configId"].clone(),
                request["params"]["value"].clone()
            ))
            .collect::<Vec<_>>(),
        vec![
            (json!("session/new"), json!(null), json!(null)),
            (
                json!("session/set_config_option"),
                json!("model"),
                json!("fast")
            ),
            (
                json!("session/set_config_option"),
                json!("effort"),
                json!("high")
            ),
            (json!("session/prompt"), json!(null), json!(null)),
        ]
    );
}

// Covers: a run's own option that moves the model does not leave the run on
// another one than its policy chose: the policy's options are set again after.
// Owner: ACP handshake (order of the policy's options and the run's).
#[tokio::test]
async fn a_runs_option_cannot_move_the_model_its_policy_chose() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = TestPolicy::new(dir.path());
    policy.config = vec![choice("model", "fast")];
    let mut request = request(dir.path(), None);
    request.overrides.runtime_options =
        std::collections::BTreeMap::from([("tier".to_owned(), "high".to_owned())]).into();
    let options = || {
        vec![
            // Every change moves the model back.
            select("model", "slow", &["slow", "fast"]),
            select("tier", "low", &["low", "high"]),
        ]
    };
    let record = exercise(
        request,
        policy,
        Script {
            config_options: options(),
            config_options_after_set: options(),
            ..script(vec![vec![text("answer"), stop()]])
        },
    )
    .await;
    let set: Vec<_> = record
        .lock()
        .unwrap()
        .requests
        .iter()
        .filter(|request| request["method"] == "session/set_config_option")
        .map(|request| request["params"]["configId"].clone())
        .collect();
    assert_eq!(set, ["model", "tier", "model"]);
}

// Covers: a rejected request answers with the agent's own reject option id,
// and the agent's later `completed` update for that call cannot masquerade as
// a successful tool run. The allow path is covered end to end by the
// Antigravity PTY scenario. Owner: ACP request/update loop; the selection table is separate.
#[tokio::test]
async fn rejected_permission_replies_and_fails_the_completed_card() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = TestPolicy::new(dir.path());
    policy.decision = PermissionDecision::Reject;
    let permission = Step::Permission {
        call: Box::new(ToolCallUpdate::new(
            "shell-1",
            ToolCallUpdateFields::new().kind(ToolKind::Execute),
        )),
        options: vec![
            PermissionOption::new("opaque-yes", "yes", PermissionOptionKind::AllowOnce),
            PermissionOption::new("opaque-no", "no", PermissionOptionKind::RejectOnce),
        ],
    };
    let completed = ToolCallUpdate::new(
        "shell-1",
        ToolCallUpdateFields::new().status(ToolCallStatus::Completed),
    );
    let record = exercise(
        request(dir.path(), None),
        policy,
        script(vec![vec![
            update(SessionUpdate::ToolCall(
                ToolCall::new("shell-1", "run").kind(ToolKind::Execute),
            )),
            permission,
            update(SessionUpdate::ToolCallUpdate(completed)),
            text("done"),
            stop(),
        ]]),
    )
    .await;
    assert_eq!(
        record.lock().unwrap().replies,
        vec![
            json!({"method":"session/request_permission", "result":{"outcome":{"outcome":"selected", "optionId":"opaque-no"}}})
        ]
    );
    let (run, events) = read_artifacts(dir.path());
    let mut card = ToolCard::new(
        ToolCardStatus::Error,
        ToolFamily::FileCommand,
        ToolHeader::call("Execute", Some("run".into())),
    );
    card.body = ToolBody::Lines(vec!["rejected by Rho permission policy".into()]);
    card.push_fact(ToolFact::Error {
        text: "rejected by Rho permission policy".into(),
    });
    let finished = events
        .into_iter()
        .filter(|event| matches!(event, AttachmentEvent::ToolFinished { .. }))
        .collect::<Vec<_>>();
    assert_eq!(
        (run.state, finished),
        (
            RunState::Ok,
            vec![AttachmentEvent::ToolFinished {
                key: Some("shell-1".into()),
                presentation: card.into()
            }]
        )
    );
}

// Covers: a blocking non-underscore/no-sessionId extension receives either a
// policy reply or method_not_found, and neither path hangs the prompt turn.
// Owner: ACP catch-all request routing, not any agent's extension policy.
#[tokio::test]
async fn extension_requests_are_always_answered() {
    let dir = tempfile::tempdir().unwrap();
    let record = exercise(
        request(dir.path(), None),
        TestPolicy::new(dir.path()),
        script(vec![vec![
            Step::Extension {
                method: "fake/ask".into(),
                params: json!({"question":"q"}),
            },
            Step::Extension {
                method: "unknown/method".into(),
                params: json!({}),
            },
            text("continued"),
            stop(),
        ]]),
    )
    .await;
    assert_eq!(
        record.lock().unwrap().replies,
        vec![
            json!({"method":"fake/ask", "result":{"answer":"continue"}}),
            json!({"method":"unknown/method", "error":Error::method_not_found()})
        ]
    );
    let (status, events) = read_artifacts(dir.path());
    assert_eq!(
        (status.state, status.result, terminal_events(&events)),
        (
            RunState::Ok,
            Some("continued".into()),
            vec![AttachmentEvent::Completed]
        )
    );
}

// Covers: parent corrections use a second turn in the same session, are
// journaled only after prompt delivery, and a sealed run rejects late sends.
// Owner: ACP turn scheduling; in-flight seal semantics live with the queue.
#[tokio::test]
async fn queued_parent_message_becomes_next_prompt_and_port_seals() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, inbox) = message_channel();
    handle.send("course correction".into()).unwrap();
    let record = exercise(
        request(dir.path(), Some(inbox)),
        TestPolicy::new(dir.path()),
        script(vec![
            vec![text("first"), stop()],
            vec![text("corrected"), stop()],
        ]),
    )
    .await;
    assert_eq!(
        handle.send("late".into()),
        Err(ParentMessageSendError::Closed)
    );
    let prompts = record
        .lock()
        .unwrap()
        .requests
        .iter()
        .filter(|request| request["method"] == "session/prompt")
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        prompts,
        vec![
            json!({"method":"session/prompt", "params":{"sessionId":"scripted-session", "prompt":[{"type":"text", "text":"task"}]}}),
            json!({"method":"session/prompt", "params":{"sessionId":"scripted-session", "prompt":[{"type":"text", "text":frame_parent_message("course correction")}]}})
        ]
    );
    let (status, events) = read_artifacts(dir.path());
    assert_eq!(
        (
            status.state,
            status.result,
            status.turns,
            terminal_events(&events)
        ),
        (
            RunState::Ok,
            Some("corrected".into()),
            2,
            vec![AttachmentEvent::Completed]
        )
    );
    let messages = events
        .into_iter()
        .filter(|event| matches!(event, AttachmentEvent::Message(_)))
        .collect::<Vec<_>>();
    assert_eq!(
        messages,
        vec![AttachmentEvent::Message(Box::new(
            crate::presentation::parent_message_card(
                "course correction".into(),
                rho_protocol::display::NotificationDelivery::Queued,
                "sent as the next agent turn".into()
            )
        ))]
    );
}

/// Run `script`, sending one parent message once the fake waits mid-turn.
async fn run_with_mid_turn_message(dir: &std::path::Path, script: Script) -> Arc<Mutex<Record>> {
    let (handle, inbox) = message_channel();
    let (client, agent) = Channel::duplex();
    let (fake, record, mut signals) = ScriptedAgent::new(script);
    tokio::time::timeout(TEST_BUDGET, async {
        let send = async {
            while let Some(signal) = signals.recv().await {
                if signal == Signal::Waiting {
                    handle.send("course correction".into()).unwrap();
                    break;
                }
            }
        };
        let (client, agent, ()) = tokio::join!(
            run_on_channel(request(dir, Some(inbox)), TestPolicy::new(dir), client),
            fake.run(agent),
            send
        );
        client.unwrap();
        agent.unwrap();
    })
    .await
    .expect("run with a mid-turn parent message finished");
    record
}

fn prompts_and_steers(record: &Mutex<Record>) -> Vec<serde_json::Value> {
    record
        .lock()
        .unwrap()
        .requests
        .iter()
        .filter(|request| {
            request["method"] == "session/prompt" || request["method"] == "_session/steering"
        })
        .cloned()
        .collect()
}

fn parent_cards(events: Vec<AttachmentEvent>) -> Vec<AttachmentEvent> {
    events
        .into_iter()
        .filter(|event| matches!(event, AttachmentEvent::Message(_)))
        .collect()
}

fn task_prompt() -> serde_json::Value {
    json!({"method":"session/prompt", "params":{"sessionId":"scripted-session", "prompt":[{"type":"text", "text":"task"}]}})
}

fn steer_request() -> serde_json::Value {
    json!({"method":"_session/steering", "params":{
        "sessionId":"scripted-session",
        "prompt":[{"type":"text", "text":frame_parent_message("course correction")}],
        "_meta":{"steering":{"idleBehavior":"promptRequired"}},
    }})
}

// Covers: an agent that advertises steering takes a mid-turn parent message
// through `_session/steering` into the running turn, with no second prompt.
// Owner: ACP turn scheduling. The fake signals readiness rather than sleeping.
#[tokio::test]
async fn steering_agent_takes_parent_message_into_running_turn() {
    let dir = tempfile::tempdir().unwrap();
    let record = run_with_mid_turn_message(
        dir.path(),
        Script {
            steering: true,
            ..script(vec![vec![
                text("working"),
                Step::AwaitSteer,
                text(" steered"),
                stop(),
            ]])
        },
    )
    .await;
    assert_eq!(
        prompts_and_steers(&record),
        vec![task_prompt(), steer_request()]
    );
    let (status, events) = read_artifacts(dir.path());
    assert_eq!(
        (status.state, status.turns, parent_cards(events)),
        (
            RunState::Ok,
            1,
            vec![AttachmentEvent::Message(Box::new(
                crate::presentation::parent_message_card(
                    "course correction".into(),
                    rho_protocol::display::NotificationDelivery::Received,
                    "steered into the running turn".into()
                )
            ))]
        )
    );
}

// Covers: on v1 too, a run stays open between turns while its host still owes
// it a message, however long that takes: the message goes as the next turn,
// whose reply is the run's answer, and a host whose work ends without one
// lets the run end on the reply it had. Between turns a cancel stops the run
// at once, and an agent that goes away costs the run no answer. Kills: a run
// that ends with its turn, so the result of work a served tool started is
// lost, and one that never ends.
// Owner: ACP v1 run boundary (the host's work).
#[tokio::test(start_paused = true)]
async fn v1_stays_while_its_host_owes_a_message() {
    use crate::cli_runtime::parent_messages::Owed;
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        time::Duration,
    };

    enum Then {
        Message,
        Nothing,
        Cancel,
        AgentGone,
    }
    // (what comes after 3000 s, how the run ends, its answer, its notices)
    let cases = [
        (Then::Message, (RunState::Ok, "heard", 0)),
        (Then::Nothing, (RunState::Ok, "started", 0)),
        (Then::Cancel, (RunState::Stopped, "started", 0)),
        (Then::AgentGone, (RunState::Ok, "started", 1)),
    ];
    for (then, (state, answer, notices)) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (handle, mut inbox) = message_channel();
        let owes = Arc::new(AtomicBool::new(true));
        let (looked, changed) = tokio::sync::watch::channel(());
        let now = Arc::clone(&owes);
        inbox.stay_while(Owed {
            now: Arc::new(move || now.load(Ordering::Relaxed)),
            changed,
        });
        let request = request(dir.path(), Some(inbox));
        let cancellation = request.cancellation.clone();
        let (client, agent) = Channel::duplex();
        let (fake, _record, _signals) = ScriptedAgent::new(script(vec![
            vec![text("started"), stop()],
            vec![text("heard"), stop()],
        ]));
        let begun = tokio::time::Instant::now();
        let agent = async {
            match then {
                Then::AgentGone => {
                    let _ = tokio::time::timeout(Duration::from_secs(3_000), fake.run(agent)).await;
                }
                Then::Message | Then::Nothing | Then::Cancel => {
                    let _ = fake.run(agent).await;
                }
            }
        };
        let host = async {
            tokio::time::sleep(Duration::from_secs(3_000)).await;
            match then {
                Then::Message => handle.send("the result".into()).unwrap(),
                Then::Nothing => {}
                Then::Cancel => return cancellation.cancel(),
                Then::AgentGone => return,
            }
            owes.store(false, Ordering::Relaxed);
            looked.send_replace(());
        };
        let (ran, (), ()) = tokio::join!(
            run_on_channel(request, TestPolicy::new(dir.path()), client),
            agent,
            host
        );
        ran.unwrap();

        let (status, events) = read_artifacts(dir.path());
        let noticed = events
            .iter()
            .filter(|event| matches!(event, AttachmentEvent::Notice(_)))
            .count();
        // timing-ok: tokio's paused clock (start_paused)
        assert_eq!(
            (
                status.state,
                status.result.as_deref(),
                noticed,
                begun.elapsed().as_secs(),
            ),
            (state, Some(answer), notices, 3_000)
        );
    }
}

// Covers: a parent message already waiting when the prompt goes out reaches
// that turn. Output the agent sends before queueing the turn (an open task
// plan) gets the steer declined; Rho retries on the turn's next output instead
// of pushing the correction past the turn it was meant for.
// Owner: ACP turn scheduling.
#[tokio::test]
async fn message_waiting_at_prompt_time_is_steered_once_the_turn_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, inbox) = message_channel();
    handle.send("course correction".into()).unwrap();
    let (client, agent) = Channel::duplex();
    let (fake, record, _signals) = ScriptedAgent::new(Script {
        steering: true,
        ..script(vec![vec![
            Step::BeforeQueued {
                update: Box::new(SessionUpdate::Plan(
                    agent_client_protocol::v1::schema::Plan::new(Vec::new()),
                )),
            },
            text("working"),
            Step::AwaitSteer,
            text(" steered"),
            stop(),
        ]])
    });
    tokio::time::timeout(TEST_BUDGET, async {
        let (client, agent) = tokio::join!(
            run_on_channel(
                request(dir.path(), Some(inbox)),
                TestPolicy::new(dir.path()),
                client
            ),
            fake.run(agent),
        );
        client.unwrap();
        agent.unwrap();
    })
    .await
    .expect("run with a waiting parent message finished");
    assert_eq!(
        prompts_and_steers(&record),
        vec![task_prompt(), steer_request(), steer_request()]
    );
    let (status, _) = read_artifacts(dir.path());
    assert_eq!(
        (status.state, status.result),
        (RunState::Ok, Some("working steered".into()))
    );
}

/// `text` from the parent, as the prompt an agent takes it in
/// ([`Dialect::Prompt`]).
fn parent_prompt(text: &str) -> serde_json::Value {
    json!({"method":"session/prompt", "params":{"sessionId":"scripted-session", "prompt":[{"type":"text", "text":frame_parent_message(text)}]}})
}

/// Runs `script`, whose agent is steered by prompts, and sends one of
/// `messages` each time the fake waits; the run is cancelled at a wait
/// after the last.
async fn run_steered_by_prompts(
    dir: &std::path::Path,
    messages: &[&str],
    script: Script,
) -> Arc<Mutex<Record>> {
    let (handle, inbox) = message_channel();
    let request = request(dir, Some(inbox));
    let cancellation = request.cancellation.clone();
    let policy = TestPolicy {
        steering: Dialect::Prompt,
        ..TestPolicy::new(dir)
    };
    let (client, agent) = Channel::duplex();
    let (fake, record, mut signals) = ScriptedAgent::new(script);
    tokio::time::timeout(TEST_BUDGET, async {
        let send = async {
            let mut messages = messages.iter();
            while let Some(signal) = signals.recv().await {
                if signal != Signal::Waiting {
                    continue;
                }
                match messages.next() {
                    Some(message) => handle.send((*message).to_owned()).unwrap(),
                    None => cancellation.cancel(),
                }
            }
        };
        let (client, agent, ()) = tokio::join!(
            run_on_channel(request, policy, client),
            fake.run(agent),
            send
        );
        client.unwrap();
        agent.unwrap();
    })
    .await
    .expect("run steered by prompts finished");
    record
}

fn steered_card(text: &str) -> AttachmentEvent {
    AttachmentEvent::Message(Box::new(crate::presentation::parent_message_card(
        text.into(),
        rho_protocol::display::NotificationDelivery::Received,
        "steered into the running turn".into(),
    )))
}

// Covers: an agent that takes a second `session/prompt` into its running
// turn, answering the one before it at once: the turn goes on through two
// steers and the permission it asks between them, and ends once, with
// everything the agent said, when the last prompt is answered. Kills: a run
// that ends, or loses later text, at the first prompt's answer.
// Owner: ACP turn scheduling.
#[tokio::test]
async fn a_turn_steered_by_prompts_ends_with_the_last_answer() {
    let dir = tempfile::tempdir().unwrap();
    let record = run_steered_by_prompts(
        dir.path(),
        &["first", "second"],
        Script {
            prompt_steers: true,
            ..script(vec![vec![
                text("working"),
                Step::AwaitSteer,
                text(" one"),
                Step::Permission {
                    call: Box::new(ToolCallUpdate::new(
                        "call-1",
                        ToolCallUpdateFields::new().kind(ToolKind::Execute),
                    )),
                    options: vec![PermissionOption::new(
                        "allow",
                        "Allow",
                        PermissionOptionKind::AllowOnce,
                    )],
                },
                Step::AwaitSteer,
                text(" two"),
                text(" done"),
                stop(),
            ]])
        },
    )
    .await;
    assert_eq!(
        prompts_and_steers(&record),
        vec![
            task_prompt(),
            parent_prompt("first"),
            parent_prompt("second")
        ]
    );
    assert_eq!(
        record.lock().unwrap().replies,
        vec![
            json!({"method":"session/request_permission", "result":{"outcome":{"outcome":"selected", "optionId":"allow"}}})
        ]
    );
    let (status, events) = read_artifacts(dir.path());
    assert_eq!(
        (
            status.state,
            status.result,
            status.turns,
            terminal_events(&events),
            parent_cards(events)
        ),
        (
            RunState::Ok,
            Some("working one two done".into()),
            1,
            vec![AttachmentEvent::Completed],
            vec![steered_card("first"), steered_card("second")]
        )
    );
}

// Covers: a prompt the agent refuses mid-turn fails neither the turn nor the
// message, which goes out again as the next turn.
// Owner: ACP turn scheduling.
#[tokio::test]
async fn a_refused_steering_prompt_becomes_the_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let record = run_steered_by_prompts(
        dir.path(),
        &["first"],
        Script {
            prompt_steers: true,
            steer_error: Some("steering exploded".into()),
            ..script(vec![
                vec![text("working"), Step::AwaitSteer, stop()],
                vec![text("corrected"), stop()],
            ])
        },
    )
    .await;
    assert_eq!(
        prompts_and_steers(&record),
        vec![
            task_prompt(),
            parent_prompt("first"),
            parent_prompt("first")
        ]
    );
    let (status, _) = read_artifacts(dir.path());
    assert_eq!(
        (status.state, status.result, status.turns),
        (RunState::Ok, Some("corrected".into()), 2)
    );
}

// Covers: a steer sent as the agent ended its turn, which the agent refuses
// after that turn's `end_turn`. Refused before any work on it, it goes out
// once more, as the next turn, and shows once; refused after some, or again
// as that turn, it fails the run. Kills: a refused late steer that fails a
// run whose turn had succeeded, and one resent without end.
// Owner: ACP turn scheduling.
#[tokio::test]
async fn a_steer_refused_after_the_turn_ended_goes_out_once_more() {
    let worked = SessionUpdate::AgentMessageChunk(ContentChunk::new(" on it".to_owned().into()));
    let answered = vec![text("corrected"), stop()];
    let cases = [
        ("no work", vec![], vec![answered.clone()], 3, RunState::Ok),
        (
            "some work",
            vec![worked],
            vec![answered],
            2,
            RunState::Error,
        ),
        ("refused again", vec![], vec![], 3, RunState::Error),
    ];
    for (case, updates, next_turns, prompts, state) in cases {
        let dir = tempfile::tempdir().unwrap();
        let mut turns = vec![vec![text("working"), Step::AwaitSteer]];
        turns.extend(next_turns);
        let record = run_steered_by_prompts(
            dir.path(),
            &["first"],
            Script {
                prompt_steers: true,
                steer_error: Some("too late".into()),
                refuses_late_after: Some(updates),
                ..script(turns)
            },
        )
        .await;
        let (status, events) = read_artifacts(dir.path());
        assert_eq!(
            (
                prompts_and_steers(&record).len(),
                status.state,
                parent_cards(events)
            ),
            (prompts, state, vec![steered_card("first")]),
            "{case}"
        );
        if state == RunState::Ok {
            assert_eq!(
                (status.result, status.turns),
                (Some("corrected".into()), 2),
                "{case}"
            );
        }
    }
}

// Covers: cancelling a turn a steer joined stops the run and keeps the steer
// as delivered, whether the turn goes on in the steer already or Rho has yet
// to read that the agent took it. Kills: a cancel that ends the run on the
// earlier prompt's answer and loses a message the agent read.
// Owner: ACP lifecycle.
#[tokio::test]
async fn a_turn_steered_by_a_prompt_is_cancelled() {
    for late_handoff in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        run_steered_by_prompts(
            dir.path(),
            &["first"],
            Script {
                prompt_steers: true,
                late_handoff,
                ..script(vec![vec![text("working"), Step::AwaitSteer, Step::Hang]])
            },
        )
        .await;
        let (status, events) = read_artifacts(dir.path());
        assert_eq!(
            (
                status.state,
                status.result,
                terminal_events(&events),
                parent_cards(events)
            ),
            (
                RunState::Stopped,
                Some("working".into()),
                vec![AttachmentEvent::Cancelled],
                vec![steered_card("first")]
            ),
            "late_handoff: {late_handoff}"
        );
    }
}

// Covers: a steer the agent declines (no running turn) or fails is not lost:
// it becomes the next prompt, exactly once.
// Owner: ACP turn scheduling.
#[tokio::test]
async fn declined_or_failed_steer_becomes_next_turn() {
    let cases = [
        (
            Some(json!({"outcome":"promptRequired", "reason":"noRunningTurn"})),
            None,
        ),
        (None, Some("steering exploded".to_owned())),
    ];
    for (steer_reply, steer_error) in cases {
        let dir = tempfile::tempdir().unwrap();
        let record = run_with_mid_turn_message(
            dir.path(),
            Script {
                steering: true,
                steer_reply,
                steer_error,
                ..script(vec![
                    vec![text("first"), Step::AwaitSteer, stop()],
                    vec![text("corrected"), stop()],
                ])
            },
        )
        .await;
        assert_eq!(
            prompts_and_steers(&record),
            vec![
                task_prompt(),
                steer_request(),
                json!({"method":"session/prompt", "params":{"sessionId":"scripted-session", "prompt":[{"type":"text", "text":frame_parent_message("course correction")}]}}),
            ]
        );
        let (status, events) = read_artifacts(dir.path());
        assert_eq!(
            (
                status.state,
                status.result,
                status.turns,
                parent_cards(events)
            ),
            (
                RunState::Ok,
                Some("corrected".into()),
                2,
                vec![AttachmentEvent::Message(Box::new(
                    crate::presentation::parent_message_card(
                        "course correction".into(),
                        rho_protocol::display::NotificationDelivery::Queued,
                        "sent as the next agent turn".into()
                    )
                ))]
            )
        );
    }
}

// Covers: a declined steer waiting for a next turn that a failed turn never
// starts is reported as undelivered, not silently dropped or sent anyway.
// Owner: ACP turn scheduling.
#[tokio::test]
async fn held_message_is_reported_when_the_turn_fails() {
    let dir = tempfile::tempdir().unwrap();
    let record = run_with_mid_turn_message(
        dir.path(),
        Script {
            steering: true,
            steer_reply: Some(json!({"outcome":"promptRequired", "reason":"noRunningTurn"})),
            ..script(vec![vec![
                text("first"),
                Step::AwaitSteer,
                Step::Stop {
                    reason: StopReason::Refusal,
                },
            ]])
        },
    )
    .await;
    assert_eq!(
        prompts_and_steers(&record),
        vec![task_prompt(), steer_request()]
    );
    let (status, events) = read_artifacts(dir.path());
    assert_eq!(
        (
            status.state,
            events
                .into_iter()
                .filter(|event| matches!(event, AttachmentEvent::Notice(text) if text.contains("parent message")))
                .collect::<Vec<_>>()
        ),
        (
            RunState::Error,
            vec![AttachmentEvent::Notice(
                "acp: a parent message was not delivered: the run ended before its next turn"
                    .into()
            )]
        )
    );
}

// Covers: cancel mid-turn sends session/cancel and settles Stopped with the
// partial result whether the agent answers the cancelled prompt or hangs up,
// without turning it into success/error or writing two terminals.
// Owner: ACP lifecycle. The fake signals readiness rather than sleeping.
#[tokio::test]
async fn cancellation_is_a_protocol_notification_and_stopped_terminal() {
    for ending in [Step::Hang, Step::DisconnectOnCancel] {
        let dir = tempfile::tempdir().unwrap();
        let request = request(dir.path(), None);
        let cancellation = request.cancellation.clone();
        let (client, agent) = Channel::duplex();
        let (fake, record, mut signals) =
            ScriptedAgent::new(script(vec![vec![text("partial"), ending]]));
        tokio::time::timeout(TEST_BUDGET, async {
            let cancel = async {
                loop {
                    match signals
                        .recv()
                        .await
                        .expect("fake remains connected until waiting")
                    {
                        Signal::Waiting => break,
                        Signal::Prompt | Signal::Cancel => {}
                    }
                }
                cancellation.cancel();
            };
            let (client, agent, ()) = tokio::join!(
                run_on_channel(request, TestPolicy::new(dir.path()), client),
                fake.run(agent),
                cancel
            );
            client.unwrap();
            agent.unwrap();
        })
        .await
        .expect("cancelled run finished");
        let cancellations = record
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|request| request["method"] == "session/cancel")
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            cancellations,
            vec![json!({"method":"session/cancel", "params":{"sessionId":"scripted-session"}})]
        );
        let (status, events) = read_artifacts(dir.path());
        assert_eq!(
            (
                status.state,
                status.result,
                status.runtime_session_id,
                terminal_events(&events)
            ),
            (
                RunState::Stopped,
                Some("partial".into()),
                Some("scripted-session".into()),
                vec![AttachmentEvent::Cancelled]
            )
        );
    }
}

// Covers: setup failures name the wire step, unavailable modes or select
// options never prompt, an agent leaving its required mode mid-turn fails the
// run, and EOF mid-turn fails instead of hanging or inventing a stop reason.
// Owner: ACP runtime error boundaries. Only required diagnostic context is checked.
#[tokio::test]
async fn setup_and_connection_failures_are_terminal_errors() {
    let cases = [
        (
            Script {
                new_session_error: Some("authRequired: login required".into()),
                ..Script::default()
            },
            None,
            None,
            "session/new",
            "authRequired",
            false,
        ),
        (
            Script::default(),
            Some("plan"),
            None,
            "session/set_mode",
            "plan",
            false,
        ),
        (
            Script {
                modes: vec!["plan".into()],
                set_mode_error: Some("mode denied".into()),
                ..Script::default()
            },
            Some("plan"),
            None,
            "session/set_mode",
            "mode denied",
            false,
        ),
        (
            Script {
                initialize_error: Some("bad version".into()),
                ..Script::default()
            },
            None,
            None,
            "initialize",
            "bad version",
            false,
        ),
        (
            Script {
                authenticate_error: Some("bad auth".into()),
                ..Script::default()
            },
            None,
            Some("login"),
            "authenticate",
            "bad auth",
            false,
        ),
        (
            Script {
                modes: vec!["plan".into(), "default".into()],
                ..script(vec![vec![
                    update(SessionUpdate::CurrentModeUpdate(CurrentModeUpdate::new(
                        "default",
                    ))),
                    text("edited anyway"),
                    stop(),
                ]])
            },
            Some("plan"),
            None,
            "acp",
            "leaving required mode `plan`",
            true,
        ),
        (
            script(vec![vec![Step::Disconnect]]),
            None,
            None,
            "acp",
            "closed",
            true,
        ),
    ];
    let config_cases = [
        (
            Script::default(),
            "session/set_config_option `model`",
            "does not advertise select option `model`",
        ),
        (
            Script {
                config_options: vec![select("model", "slow", &["slow", "medium"])],
                ..Script::default()
            },
            "session/set_config_option `model`",
            "value `fast` is not advertised (available: slow, medium)",
        ),
    ]
    .map(|(script, step, detail)| {
        (
            script,
            None,
            None,
            vec![choice("model", "fast")],
            step,
            detail,
            false,
        )
    });
    let cases = cases
        .map(|(script, mode, auth, step, detail, prompted)| {
            (script, mode, auth, vec![], step, detail, prompted)
        })
        .into_iter()
        .chain(config_cases);
    for (script, mode, auth, config, step, detail, prompted) in cases {
        let dir = tempfile::tempdir().unwrap();
        let mut policy = TestPolicy::new(dir.path());
        policy.mode = mode.map(str::to_owned);
        policy.auth = auth.map(str::to_owned);
        policy.config = config;
        let record = exercise(request(dir.path(), None), policy, script).await;
        let (status, events) = read_artifacts(dir.path());
        assert_eq!(status.state, RunState::Error);
        let error = status.error.unwrap();
        assert!(
            error.contains(step) && error.contains(detail),
            "required ACP diagnostic context: {error}"
        );
        assert_eq!(
            terminal_events(&events),
            vec![AttachmentEvent::Failed(error)]
        );
        // A session the run never prompted never got the agent's
        // instructions, so the run names none for a later turn to resume.
        assert_eq!(
            (
                record
                    .lock()
                    .unwrap()
                    .requests
                    .iter()
                    .any(|request| request["method"] == "session/prompt"),
                status.runtime_session_id.is_some(),
            ),
            (prompted, prompted),
            "{step}: {detail}"
        );
    }
}

// Covers: ACP v1 forwards image content blocks verbatim when the agent
// advertises `promptCapabilities.image`, and fails before `session/new` when
// the agent does not advertise image prompt support.
// Owner: ACP v1 driver (`acp_runtime::driver`).
#[tokio::test]
async fn v1_image_prompts_require_capability_and_forward_image_blocks() {
    use crate::cli_runtime::{CliPrompt, PromptBlock};

    let image_prompt = CliPrompt::from_blocks(vec![
        PromptBlock::Text {
            text: "inspect".into(),
        },
        PromptBlock::Image {
            mime_type: "image/png".into(),
            data: "iVBORw0KGgo=".into(),
        },
    ]);

    let ok_dir = tempfile::tempdir().unwrap();
    let mut ok_req = request(ok_dir.path(), None);
    ok_req.prompt = image_prompt.clone();
    let ok_record = exercise(
        ok_req,
        TestPolicy::new(ok_dir.path()),
        Script {
            image_prompts: true,
            ..script(vec![vec![
                text("saw image"),
                Step::Stop {
                    reason: StopReason::EndTurn,
                },
            ]])
        },
    )
    .await;
    let (ok_status, ok_events) = read_artifacts(ok_dir.path());
    let sent: Vec<serde_json::Value> = ok_record
        .lock()
        .unwrap()
        .requests
        .iter()
        .filter(|req| req["method"] == "session/prompt")
        .map(|req| req["params"]["prompt"].clone())
        .collect();
    assert_eq!(
        (
            ok_status.state,
            ok_status.result,
            sent,
            ok_events.first().cloned()
        ),
        (
            RunState::Ok,
            Some("saw image".into()),
            vec![json!([
                {"type": "text", "text": "inspect"},
                {"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="},
            ])],
            Some(AttachmentEvent::PromptContent(vec![
                rho_protocol::ContentBlock::Text {
                    text: "inspect".into(),
                },
                rho_protocol::ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: "iVBORw0KGgo=".into(),
                },
            ])),
        )
    );

    let refused_dir = tempfile::tempdir().unwrap();
    let mut refused_req = request(refused_dir.path(), None);
    refused_req.prompt = image_prompt;
    let refused_record = exercise(
        refused_req,
        TestPolicy::new(refused_dir.path()),
        Script {
            image_prompts: false,
            ..script(vec![vec![
                text("unreachable"),
                Step::Stop {
                    reason: StopReason::EndTurn,
                },
            ]])
        },
    )
    .await;
    let (refused_status, _) = read_artifacts(refused_dir.path());
    let methods: Vec<String> = refused_record
        .lock()
        .unwrap()
        .requests
        .iter()
        .map(|req| req["method"].as_str().unwrap_or_default().to_owned())
        .collect();
    let error = refused_status.error.unwrap_or_default();
    assert!(
        error.contains("promptCapabilities.image"),
        "expected missing capability diagnostic: {error}"
    );
    assert_eq!(
        (refused_status.state, methods),
        (RunState::Error, vec!["initialize".to_owned()])
    );
}
