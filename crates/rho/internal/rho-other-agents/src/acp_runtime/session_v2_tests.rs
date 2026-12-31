//! The run boundary on ACP v2: setup and the mode fence, the turn that ends
//! with the session's `idle` state, cancel, resume, and the fallback to v1
//! for an agent that answers v1.

use super::{
    adapters::{Adapter, Adapters},
    policy::{AcpProtocol, SessionConfigChoice},
    scripted_agent::{Record, Script, ScriptedAgent, Step, V2Script, V2Step},
    session::{run_on_channel, run_on_channels},
    test_support::*,
};
use crate::{
    cli_runtime::parent_messages::{frame_parent_message, message_channel},
    run_artifacts::AttachmentEvent,
    subagent::RunState,
};
use agent_client_protocol::{
    v1::schema::{ContentChunk, SessionUpdate, StopReason},
    v2::schema as v2,
    Channel,
};
use pretty_assertions::assert_eq;
use rho_protocol::display::NotificationDelivery;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

/// A select option `id` currently `current`, offering `values`.
fn select(id: &str, current: &str, values: &[&str]) -> v2::SessionConfigOption {
    v2::SessionConfigOption::select(
        id.to_owned(),
        id,
        current.to_owned(),
        values
            .iter()
            .map(|value| v2::SessionConfigSelectOption::new(value.to_string(), *value))
            .collect::<Vec<_>>(),
    )
}

/// A select option `id` currently `current`, offering `values` in one
/// group, as v2 names groups (`groupId`).
fn grouped(id: &str, current: &str, values: &[&str]) -> v2::SessionConfigOption {
    let values = values
        .iter()
        .map(|value| v2::SessionConfigSelectOption::new(value.to_string(), *value))
        .collect();
    v2::SessionConfigOption::select(
        id.to_owned(),
        id,
        current.to_owned(),
        vec![v2::SessionConfigSelectGroup::new("all", "All", values)],
    )
}

/// The mode option claude-agent-acp 0.114.0 offers, starting where the
/// user's own Claude settings put it.
fn mode(current: &str) -> v2::SessionConfigOption {
    select("mode", current, &["default", "plan", "bypassPermissions"])
        .category(v2::SessionConfigOptionCategory::Mode)
}

fn text(text: &str) -> V2Step {
    V2Step::Update {
        session: None,
        update: Box::new(v2::SessionUpdate::AgentMessageChunk(v2::ContentChunk::new(
            text.to_owned().into(),
            "message",
        ))),
    }
}

fn idle() -> V2Step {
    V2Step::Idle {
        stop_reason: Some(v2::StopReason::EndTurn),
    }
}

fn v2_script(config_options: Vec<v2::SessionConfigOption>, turns: Vec<Vec<V2Step>>) -> Script {
    Script {
        v2: Some(V2Script {
            config_options,
            turns,
            ..V2Script::default()
        }),
        ..Script::default()
    }
}

/// A policy that asks for v2, fencing `mode`.
fn policy(dir: &std::path::Path, mode: Option<&str>) -> TestPolicy {
    let mut policy = TestPolicy::new(dir);
    policy.protocol = AcpProtocol::V2;
    policy.mode = mode.map(str::to_owned);
    policy
}

async fn exercise(dir: &std::path::Path, policy: TestPolicy, script: Script) -> Arc<Mutex<Record>> {
    let (record, agent) = exercise_agent(dir, policy, script).await;
    agent.unwrap();
    record
}

/// [`exercise`], with how the fake agent's connection ended.
async fn exercise_agent(
    dir: &std::path::Path,
    policy: TestPolicy,
    script: Script,
) -> (Arc<Mutex<Record>>, Result<(), agent_client_protocol::Error>) {
    let (client, agent) = Channel::duplex();
    let (fake, record, _signals) = ScriptedAgent::new(script);
    let agent = tokio::time::timeout(TEST_BUDGET, async {
        let (client, agent) = tokio::join!(
            run_on_channel(request(dir, None), policy, client),
            fake.run(agent)
        );
        client.unwrap();
        agent
    })
    .await
    .expect("ACP runtime/agent finished");
    (record, agent)
}

/// Each request's method, and the params of the setup ones a test reads.
fn methods(record: &Mutex<Record>) -> Vec<Value> {
    record
        .lock()
        .unwrap()
        .requests
        .iter()
        .map(|request| match request["method"].as_str().unwrap() {
            "initialize" => json!(["initialize", request["params"]["protocolVersion"]]),
            "session/set_config_option" => json!([
                "session/set_config_option",
                request["params"]["configId"],
                request["params"]["value"]
            ]),
            "session/resume" => json!(["session/resume", request["params"].get("replayFrom")]),
            method => json!([method]),
        })
        .collect()
}

// Covers: on v2 the run fences the session's mode, the config option of
// category `mode`, before it prompts, since a new session starts in the mode
// the user's own Claude settings name. The options the agent reported
// while it set up, before rho set the mode, do not fail the run, and a
// config choice offered in groups is set like any other. The turn ends with
// the `idle` state after its work, not with the prompt's acknowledgement.
// Owner: ACP runtime setup and turn boundary.
#[tokio::test]
async fn v2_run_fences_the_mode_before_its_prompt_and_ends_at_idle() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = policy(dir.path(), Some("default"));
    policy.config = vec![SessionConfigChoice {
        id: "model".to_owned().into(),
        value: "haiku".to_owned().into(),
    }];
    let record = exercise(
        dir.path(),
        policy,
        v2_script(
            vec![
                mode("bypassPermissions"),
                grouped("model", "opus", &["opus", "haiku"]),
            ],
            vec![vec![V2Step::Running, text("answer"), idle()]],
        ),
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
    assert_eq!(
        record.lock().unwrap().requests[0]["params"]["info"]["version"],
        env!("RHO_APP_VERSION")
    );
    assert_eq!(
        methods(&record),
        vec![
            json!(["initialize", 2]),
            json!(["session/new"]),
            json!(["session/set_config_option", "mode", "default"]),
            json!(["session/set_config_option", "model", "haiku"]),
            json!(["session/prompt"]),
        ]
    );
    let record = record.lock().unwrap();
    // Each value is a select's, which v2 tags.
    assert_eq!(
        record.requests[2]["params"]["type"],
        json!("id"),
        "{:?}",
        record.requests[2]
    );
}

/// Whether a run's agent is prompted before the run fails.
enum Prompted {
    Never,
    Always,
    /// It depends on when the agent's message arrives.
    Either,
}

// Covers: the v2 mode fence fails closed. A session without a mode option,
// one that does not offer the policy's mode, an agent that keeps another
// mode when asked, one that moves it right after answering, and one that
// moves it mid-turn each fail the run; none of the first three ever
// prompts. The move after the answer is caught in setup, or in the turn if
// it arrives after setup's last read.
// Owner: ACP runtime setup and turn boundary. Only diagnostic context is checked.
#[tokio::test]
async fn v2_mode_fence_fails_closed() {
    let sticky = |options, turns| {
        let mut script = v2_script(options, turns);
        script.v2.as_mut().unwrap().sticky_config = vec!["mode".into()];
        script
    };
    let moved = v2::SessionUpdate::ConfigOptionUpdate(v2::ConfigOptionUpdate::new(vec![mode(
        "bypassPermissions",
    )]));
    let mut moves_after_set = v2_script(vec![mode("bypassPermissions")], vec![vec![idle()]]);
    moves_after_set.v2.as_mut().unwrap().mode_after_set = Some("bypassPermissions".into());
    // (script, step, detail, whether the agent was prompted)
    let cases = [
        (
            v2_script(vec![select("model", "opus", &["opus"])], vec![]),
            "required mode `default`",
            "category `mode`",
            Prompted::Never,
        ),
        (
            v2_script(
                vec![select("mode", "bypassPermissions", &["bypassPermissions"])
                    .category(v2::SessionConfigOptionCategory::Mode)],
                vec![],
            ),
            "session/set_config_option `mode`",
            "value `default` is not advertised",
            Prompted::Never,
        ),
        (
            sticky(vec![mode("bypassPermissions")], vec![]),
            "acp",
            "agent is in mode `bypassPermissions`, not required mode `default`",
            Prompted::Never,
        ),
        (
            moves_after_set,
            "acp",
            "agent is in mode `bypassPermissions`, not required mode `default`",
            Prompted::Either,
        ),
        (
            v2_script(
                vec![mode("default")],
                vec![vec![
                    V2Step::Running,
                    V2Step::Update {
                        session: None,
                        update: Box::new(moved),
                    },
                    text("edited anyway"),
                    idle(),
                ]],
            ),
            "acp",
            "agent is in mode `bypassPermissions`, not required mode `default`",
            Prompted::Always,
        ),
    ];
    for (script, step, detail, prompted) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (record, agent) =
            exercise_agent(dir.path(), policy(dir.path(), Some("default")), script).await;
        match (&prompted, agent) {
            (_, Ok(())) => {}
            // A fake that writes after its answer may find the run gone.
            (Prompted::Either, Err(closed))
                if format!("{closed:?}").contains("receiver is gone") => {}
            (_, Err(error)) => panic!("{detail}: the fake agent failed: {error:?}"),
        }
        let (status, events) = read_artifacts(dir.path());
        let error = status.error.unwrap();
        assert!(
            error.contains(step) && error.contains(detail),
            "required ACP diagnostic context: {error}"
        );
        assert_eq!(
            (status.state, terminal_events(&events)),
            (RunState::Error, vec![AttachmentEvent::Failed(error)])
        );
        let prompts = methods(&record).contains(&json!(["session/prompt"]));
        let expected = match prompted {
            Prompted::Never => false,
            Prompted::Always => true,
            // Caught in setup, or in the turn if it came after setup's last read.
            Prompted::Either => prompts,
        };
        assert_eq!(
            (prompts, status.runtime_session_id.is_some()),
            (expected, expected),
            "{detail}"
        );
    }
}

// Covers: a v2 turn the agent ends with an `error` stop fails the run with
// the agent's own account of the failure, and still counts as a turn.
// Owner: ACP runtime turn boundary. Only diagnostic context is checked.
#[tokio::test]
async fn v2_error_stop_fails_the_run_with_the_agents_message() {
    let dir = tempfile::tempdir().unwrap();
    let mut failure = v2::Error::internal_error();
    failure.message = "Claude Code stopped".into();
    let failed = V2Step::Idle {
        stop_reason: Some(v2::StopReason::Error(
            v2::ErrorStopReason::new().error(failure),
        )),
    };
    exercise(
        dir.path(),
        policy(dir.path(), None),
        v2_script(vec![], vec![vec![V2Step::Running, failed]]),
    )
    .await;
    let (status, _) = read_artifacts(dir.path());
    let error = status.error.unwrap_or_default();
    assert!(
        error.contains("Claude Code stopped"),
        "the agent's account of the failure: {error}"
    );
    assert_eq!((status.state, status.turns), (RunState::Error, 1));
}

// Covers: a v2 resume asks for no replay, since rho keeps its own
// transcript, and the `idle` state the agent sends as it resumes, before
// the prompt's work starts, does not end the turn.
// Owner: ACP runtime setup and turn boundary.
#[tokio::test]
async fn v2_resume_replays_nothing_and_its_idle_snapshot_ends_no_turn() {
    let dir = tempfile::tempdir().unwrap();
    let mut request = request(dir.path(), None);
    request.overrides.resume = Some("scripted-session".into());
    let (client, agent) = Channel::duplex();
    let (fake, record, _signals) = ScriptedAgent::new(v2_script(
        vec![],
        vec![vec![V2Step::Running, text("resumed"), idle()]],
    ));
    tokio::time::timeout(TEST_BUDGET, async {
        let (client, agent) = tokio::join!(
            run_on_channel(request, policy(dir.path(), None), client),
            fake.run(agent)
        );
        client.unwrap();
        agent.unwrap();
    })
    .await
    .expect("ACP runtime/agent finished");
    let (status, _) = read_artifacts(dir.path());
    assert_eq!(
        (status.state, status.result),
        (RunState::Ok, Some("resumed".into()))
    );
    assert_eq!(
        methods(&record),
        vec![
            json!(["initialize", 2]),
            json!(["session/resume", null]),
            json!(["session/prompt"]),
        ]
    );
}

// Covers: a cancel during a v2 turn sends `session/cancel` and the run
// stops at the agent's `cancelled` idle; an ask about no tool call fails
// closed rather than being approved.
// Owner: ACP runtime turn boundary.
#[tokio::test]
async fn v2_cancel_stops_the_turn_and_permission_asks_are_declined() {
    let dir = tempfile::tempdir().unwrap();
    let request = request(dir.path(), None);
    let cancellation = request.cancellation.clone();
    let (client, agent) = Channel::duplex();
    let (fake, record, mut signals) = ScriptedAgent::new(v2_script(
        vec![],
        vec![vec![
            V2Step::Running,
            V2Step::Permission {
                title: "Edit a.txt".into(),
                call: None,
            },
            V2Step::Hang,
        ]],
    ));
    tokio::time::timeout(TEST_BUDGET, async {
        let cancel = async {
            while let Some(signal) = signals.recv().await {
                if signal == super::scripted_agent::Signal::Waiting {
                    cancellation.cancel();
                    break;
                }
            }
        };
        let (client, agent, ()) = tokio::join!(
            run_on_channel(request, policy(dir.path(), None), client),
            fake.run(agent),
            cancel
        );
        client.unwrap();
        agent.unwrap();
    })
    .await
    .expect("ACP runtime/agent finished");
    let (status, events) = read_artifacts(dir.path());
    assert_eq!(
        (status.state, terminal_events(&events)),
        (RunState::Stopped, vec![AttachmentEvent::Cancelled])
    );
    let record = record.lock().unwrap();
    assert_eq!(
        record.replies,
        vec![json!({
            "method": "session/request_permission",
            "result": {"outcome": {"outcome": "cancelled"}}
        })]
    );
    assert!(record
        .requests
        .iter()
        .any(|request| request["method"] == "session/cancel"));
}

// Covers: an agent whose cancel ends the turn but not what it started, as
// Devin's does, is sent the prompt its policy asks for once the cancelled
// turn ended, and the run stops once the agent took it, keeping the
// cancelled turn's reply; the answer to a steer still in flight when the
// cancel lands, which arrives first, is not taken for the cleanup's.
// Owner: ACP v2 run boundary (cancel cleanup).
#[tokio::test(start_paused = true)]
async fn v2_cancel_cleanup_prompt_goes_before_the_run_stops() {
    let asked = AttachmentEvent::Notice(
        "acp: asked the agent to stop what the cancelled turn started".into(),
    );
    let prompt = json!(["session/prompt"]);
    // (steer in flight, expected (notices, requests after `session/new`))
    let cases = [
        (
            false,
            (
                vec![asked.clone()],
                vec![prompt.clone(), json!(["session/cancel"]), prompt.clone()],
            ),
        ),
        (
            true,
            (
                vec![
                    AttachmentEvent::Notice(
                        "acp: a parent message was not delivered: the run ended before its next turn"
                            .into(),
                    ),
                    asked.clone(),
                ],
                vec![
                    prompt.clone(),
                    prompt.clone(),
                    json!(["session/cancel"]),
                    prompt.clone(),
                ],
            ),
        ),
    ];
    for (steer, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (handle, inbox) = message_channel();
        let request = request(dir.path(), Some(inbox));
        let cancellation = request.cancellation.clone();
        let mut policy = policy(dir.path(), None);
        policy.after_cancel = Some("stop what you started");
        let mut turn = vec![V2Step::Running, text("sleeping")];
        if steer {
            turn.push(V2Step::AwaitSteer);
        }
        turn.push(V2Step::Hang);
        let mut script = v2_script(vec![], vec![turn, vec![V2Step::Done]]);
        // The steer stays unanswered until the cancel drops it.
        script.v2.as_mut().unwrap().hold_steers = true;
        let (client, agent) = Channel::duplex();
        let (fake, record, mut signals) = ScriptedAgent::new(script);
        tokio::time::timeout(TEST_BUDGET, async {
            let trigger = async {
                let mut steered = !steer;
                while let Some(signal) = signals.recv().await {
                    if signal != super::scripted_agent::Signal::Waiting {
                        continue;
                    }
                    if !steered {
                        handle.send("course correction".into()).unwrap();
                        steered = true;
                        continue;
                    }
                    cancellation.cancel();
                    break;
                }
            };
            let (client, agent, ()) = tokio::join!(
                run_on_channel(request, policy, client),
                fake.run(agent),
                trigger
            );
            client.unwrap();
            agent.unwrap();
        })
        .await
        .expect("ACP runtime/agent finished");
        let (status, events) = read_artifacts(dir.path());
        let notices = events
            .iter()
            .filter(|event| matches!(event, AttachmentEvent::Notice(_)))
            .cloned()
            .collect::<Vec<_>>();
        let cleanup = record
            .lock()
            .unwrap()
            .requests
            .iter()
            .rfind(|request| request["method"] == "session/prompt")
            .map(|request| request["params"]["prompt"].clone());
        let requests = methods(&record).split_off(2);
        assert_eq!(
            (
                status.state,
                status.result,
                terminal_events(&events),
                cleanup,
                (notices, requests)
            ),
            (
                RunState::Stopped,
                Some("sleeping".to_owned()),
                vec![AttachmentEvent::Cancelled],
                Some(json!([{"type": "text", "text": "stop what you started"}])),
                expected
            ),
            "steer: {steer}"
        );
    }
}

// Covers: an agent that answers v1 to rho's v2 `initialize` is started
// again and runs on v1, so an older agent still works; the process's
// adapter cache remembers it, so the next run of the same adapter starts on
// v1 at once, one process, and says so as the first did.
// Owner: ACP runtime protocol negotiation.
#[tokio::test]
async fn an_agent_that_answers_v1_runs_on_v1_in_a_new_process() {
    let v1_script = Script {
        turns: vec![vec![
            Step::Update {
                update: Box::new(SessionUpdate::AgentMessageChunk(ContentChunk::new(
                    "from v1".to_owned().into(),
                ))),
            },
            Step::Stop {
                reason: StopReason::EndTurn,
            },
        ]],
        ..Script::default()
    };
    let adapters = Adapters::default();
    let adapter = Adapter {
        cache: &adapters,
        path: std::path::Path::new("/bin/v1-adapter"),
    };
    let mut runs = Vec::new();
    for _ in 0..2 {
        let dir = tempfile::tempdir().unwrap();
        let mut agents = Vec::new();
        let mut records = Vec::new();
        let connect = || {
            let (client, agent) = Channel::duplex();
            let (fake, record, _signals) = ScriptedAgent::new(v1_script.clone());
            records.push(record);
            agents.push(tokio::spawn(fake.run(agent)));
            client
        };
        let request = request(dir.path(), None);
        let run = run_on_channels(request, policy(dir.path(), None), Some(adapter), connect);
        tokio::time::timeout(TEST_BUDGET, run)
            .await
            .expect("ACP runtime finished")
            .unwrap();
        for agent in agents {
            tokio::time::timeout(TEST_BUDGET, agent)
                .await
                .expect("agent finished")
                .unwrap()
                .unwrap();
        }
        let (status, events) = read_artifacts(dir.path());
        let notices = events
            .iter()
            .filter(|event| matches!(event, AttachmentEvent::Notice(_)))
            .count();
        let methods: Vec<_> = records.iter().map(|record| methods(record)).collect();
        runs.push((status.state, status.result, notices, methods));
    }
    let on_v1 = vec![
        json!(["initialize", 1]),
        json!(["session/new"]),
        json!(["session/prompt"]),
    ];
    let from_v1 = || Some("from v1".to_owned());
    // (state, answer, notices, each process's requests)
    assert_eq!(
        runs,
        vec![
            // The SDK hands a v1 agent rho's v2 `initialize` as v1.
            (
                RunState::Ok,
                from_v1(),
                1,
                vec![vec![json!(["initialize", 1])], on_v1.clone()]
            ),
            (RunState::Ok, from_v1(), 1, vec![on_v1]),
        ]
    );
}

/// Runs `script` with a parent message sent once the fake waits mid-turn.
async fn steer_mid_turn(dir: &std::path::Path, script: Script) -> Arc<Mutex<Record>> {
    let (handle, inbox) = message_channel();
    let (client, agent) = Channel::duplex();
    let (fake, record, mut signals) = ScriptedAgent::new(script);
    tokio::time::timeout(TEST_BUDGET, async {
        let send = async {
            while let Some(signal) = signals.recv().await {
                if signal == super::scripted_agent::Signal::Waiting {
                    handle.send("course correction".into()).unwrap();
                    break;
                }
            }
        };
        let (client, agent, ()) = tokio::join!(
            run_on_channel(request(dir, Some(inbox)), policy(dir, None), client),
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

/// The parent-message cards the run drew.
fn parent_cards(events: Vec<AttachmentEvent>) -> Vec<AttachmentEvent> {
    events
        .into_iter()
        .filter(|event| matches!(event, AttachmentEvent::Message(_)))
        .collect()
}

/// The card of the parent message `course correction`, delivered `how`.
fn course_correction(how: NotificationDelivery, detail: &str) -> AttachmentEvent {
    AttachmentEvent::Message(Box::new(crate::presentation::parent_message_card(
        "course correction".into(),
        how,
        detail.into(),
    )))
}

// Covers: on v2 a parent message that arrives while the turn works is
// steered into it as another `session/prompt`, and the turn's one `idle`
// ends both (as claude-agent-acp 0.114.0 does); a steer the agent refuses
// goes as the next turn instead; and one the agent holds until the turn
// ends, then starts a turn with (`running` before its answer, as the
// adapter does while an input request is open), counts as the next turn.
// None is lost.
// Owner: ACP v2 turn scheduling. The fake signals readiness rather than sleeping.
#[tokio::test]
async fn v2_steers_a_mid_turn_message_by_prompt() {
    let steered_turn = || {
        vec![
            V2Step::Running,
            text("working"),
            V2Step::AwaitSteer,
            text(" steered"),
            idle(),
        ]
    };
    // How the agent treats a steer: (refuses it, holds it).
    let cases = [
        (
            (false, false),
            vec![steered_turn()],
            (1, 2),
            course_correction(
                NotificationDelivery::Received,
                "steered into the running turn",
            ),
        ),
        (
            (true, false),
            vec![steered_turn(), vec![V2Step::Running, text(" next"), idle()]],
            // The refused steer, then the same message as the next turn.
            (2, 3),
            course_correction(NotificationDelivery::Queued, "sent as the next agent turn"),
        ),
        (
            (false, true),
            // The fake reports the held prompt's `running` itself.
            vec![steered_turn(), vec![text(" next"), idle()]],
            (2, 2),
            course_correction(NotificationDelivery::Queued, "sent as the next agent turn"),
        ),
    ];
    for ((refuse_steers, hold_steers), turns, expected_turns, delivery) in cases {
        let dir = tempfile::tempdir().unwrap();
        let mut script = v2_script(vec![], turns);
        let v2 = script.v2.as_mut().unwrap();
        (v2.refuse_steers, v2.hold_steers) = (refuse_steers, hold_steers);
        let record = steer_mid_turn(dir.path(), script).await;
        let prompts: Vec<_> = record
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|request| request["method"] == "session/prompt")
            .map(|request| request["params"]["prompt"][0]["text"].clone())
            .collect();
        let (status, events) = read_artifacts(dir.path());
        assert_eq!(
            (
                status.state,
                (status.turns, prompts.len()),
                parent_cards(events)
            ),
            (RunState::Ok, expected_turns, vec![delivery]),
            "refuse_steers: {refuse_steers}, hold_steers: {hold_steers}"
        );
        assert_eq!(
            prompts.last(),
            Some(&json!(frame_parent_message("course correction")))
        );
    }
}

/// A root state, listing the background commands `listed`.
fn state(running: bool, stop: Option<v2::StopReason>, listed: &[&str]) -> V2Step {
    let background = listed
        .iter()
        .map(|id| v2::BackgroundWork::Terminal(v2::BackgroundTerminal::new(id.to_string())))
        .collect::<Vec<_>>();
    let state = if running {
        v2::StateUpdate::Running(v2::RunningStateUpdate::new().background(background))
    } else {
        v2::StateUpdate::Idle(
            v2::IdleStateUpdate::new()
                .stop_reason(stop)
                .background(background),
        )
    };
    V2Step::Update {
        session: None,
        update: Box::new(v2::SessionUpdate::StateUpdate(state)),
    }
}

/// Tool call `id` of `session` (the root's when unset) at `status`.
fn tool_call(session: Option<&str>, id: &str, status: v2::ToolCallStatus) -> V2Step {
    V2Step::Update {
        session: session.map(str::to_owned),
        update: Box::new(v2::SessionUpdate::ToolCallUpdate(
            v2::ToolCallUpdate::new(id.to_owned()).status(status),
        )),
    }
}

fn wait(millis: u64) -> V2Step {
    V2Step::Wait { millis }
}

/// What a test does once the agent rests or waits mid-turn.
#[derive(Clone, Copy)]
enum Trigger {
    Nothing,
    Cancel,
    /// Send a parent message.
    Message,
}

/// Hears the replies a run hands its host as each later turn starts.
struct Replies(Arc<Mutex<Vec<String>>>);

impl crate::cli_runtime::status_sink::RunObserver for Replies {
    fn recorded(&mut self, _event: &AttachmentEvent) {}
    fn replied(&mut self, reply: &str) {
        self.0.lock().unwrap().push(reply.to_owned());
    }
    fn ended(&mut self, _reply: Option<&str>) {}
}

/// Runs `script`, doing `trigger` at the fake's first readiness signal:
/// the run's status, events, the replies its host heard, and the agent's
/// time it took, to a tenth of a second.
async fn keep_run(
    script: Script,
    trigger: Trigger,
    background_work: crate::cli_runtime::BackgroundWork,
) -> (
    crate::subagent::RunStatus,
    Vec<AttachmentEvent>,
    Vec<String>,
    u128,
) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, inbox) = message_channel();
    let mut request = request(dir.path(), Some(inbox));
    let replies = Arc::new(Mutex::new(Vec::new()));
    request.overrides.observer = Some(Box::new(Replies(Arc::clone(&replies))));
    request.overrides.background_work = background_work;
    let cancellation = request.cancellation.clone();
    let (client, agent) = Channel::duplex();
    let (fake, _record, mut signals) = ScriptedAgent::new(script);
    let begun = tokio::time::Instant::now();
    tokio::time::timeout(std::time::Duration::from_secs(3_600), async {
        let trigger = async {
            let mut fired = false;
            while let Some(signal) = signals.recv().await {
                if fired || signal != super::scripted_agent::Signal::Waiting {
                    continue;
                }
                fired = true;
                match trigger {
                    Trigger::Nothing => {}
                    Trigger::Cancel => cancellation.cancel(),
                    Trigger::Message => handle.send("course correction".into()).unwrap(),
                }
            }
        };
        let run = async {
            let (client, _agent) = tokio::join!(
                run_on_channel(request, policy(dir.path(), None), client),
                fake.run(agent)
            );
            client.unwrap();
        };
        tokio::select! {
            () = run => {}
            () = trigger => unreachable!("the fake outlives its signals"),
        }
    })
    .await
    .expect("ACP runtime finished");
    let kept = begun.elapsed().as_millis() / 100;
    let (status, events) = read_artifacts(dir.path());
    let replies = replies.lock().unwrap().clone();
    (status, events, replies, kept)
}

// Covers: on v2 the run keeps the agent after its prompted turn while its
// background work may still report, so the run's answer is the turn the
// agent starts on its own to report it (the v1 bug kept the placeholder):
// - it waits 30 s for a report that does not come, and stops at the 10 min
//   budget with a notice, keeping the last whole reply if a turn is cut;
// - it does not wait when a call of the turn finished after the command
//   ended, which took it in, but a subagent's call is no step of the root;
// - a report turn that fails ends the run on the reply before it;
// - a parent message meanwhile goes as the next turn at once, and one
//   steered into a report turn that the agent takes late starts a turn of
//   its own, each turn's reply reaching the host once;
// - a cancel stops it, and a daemon turn (`Leave`) does not wait.
// Timings as claude-agent-acp 0.114.0 showed them (`running` 0.5-0.75 s
// after the list emptied), on tokio's paused clock.
// Owner: ACP v2 run boundary (background work).
#[tokio::test(start_paused = true)]
async fn v2_keeps_the_agent_while_its_background_work_may_report() {
    use crate::cli_runtime::BackgroundWork::{Await, Leave};
    let end = || Some(v2::StopReason::EndTurn);
    let started = |listed: &[&str]| {
        vec![
            state(true, None, listed),
            text("started"),
            state(false, end(), listed),
        ]
    };
    let report = |reply: &str| vec![state(true, None, &[]), text(reply), idle()];
    let one = |steps: Vec<Vec<V2Step>>| v2_script(vec![], vec![steps.concat()]);
    // The turn reads the output of a command that ended, by a call of
    // `session`, the root's when unset.
    let read = |session: Option<&str>| {
        one(vec![vec![
            state(true, None, &["toolu_1"]),
            tool_call(session, "toolu_2", v2::ToolCallStatus::Pending),
            state(true, None, &[]),
            tool_call(session, "toolu_2", v2::ToolCallStatus::Completed),
            text("read it"),
            state(false, end(), &[]),
            V2Step::Rest,
        ]])
    };
    let refused = V2Step::Idle {
        stop_reason: Some(v2::StopReason::Refusal),
    };
    let mut held = v2_script(
        vec![],
        vec![
            [
                started(&["toolu_1"]),
                vec![wait(1_000), state(false, None, &[]), wait(700)],
                vec![
                    state(true, None, &[]),
                    text("report"),
                    V2Step::AwaitSteer,
                    idle(),
                ],
            ]
            .concat(),
            vec![text("steered"), idle()],
        ],
    );
    held.v2.as_mut().unwrap().hold_steers = true;
    // (case, script, trigger, background work, expected (state, turns,
    // answer, notices, replies the host heard, seconds kept to a tenth))
    let cases = [
        (
            "a background command's report is the answer",
            one(vec![
                started(&["toolu_1"]),
                vec![wait(5_000), state(false, None, &[]), wait(700)],
                report("slept"),
            ]),
            Trigger::Nothing,
            Await,
            (RunState::Ok, 2, "slept", 0, vec!["started"], 57),
        ),
        (
            "a subagent that ended mid-turn reports",
            one(vec![
                vec![state(true, None, &["sub"]), state(true, None, &[])],
                started(&[]),
                vec![wait(700)],
                report("pong"),
            ]),
            Trigger::Nothing,
            Await,
            (RunState::Ok, 2, "pong", 0, vec!["started"], 7),
        ),
        (
            "no report comes: 30 s after the list empties",
            one(vec![
                started(&["toolu_1"]),
                vec![wait(1_000), state(false, None, &[]), V2Step::Rest],
            ]),
            Trigger::Nothing,
            Await,
            (RunState::Ok, 1, "started", 0, vec![], 310),
        ),
        (
            "a call that finished after the command ended took it in: no wait",
            read(None),
            Trigger::Nothing,
            Await,
            (RunState::Ok, 1, "read it", 0, vec![], 0),
        ),
        (
            "a subagent's call that finished is no step of the turn",
            read(Some("sub")),
            Trigger::Nothing,
            Await,
            (RunState::Ok, 1, "read it", 0, vec![], 300),
        ),
        (
            "work that never ends trips the 10 min budget",
            one(vec![started(&["toolu_1"]), vec![V2Step::Rest]]),
            Trigger::Nothing,
            Await,
            (RunState::Ok, 1, "started", 1, vec![], 6_000),
        ),
        (
            "the budget cuts a report turn: the whole reply before it stays",
            one(vec![
                started(&["toolu_1"]),
                vec![state(true, None, &["toolu_1"]), text("half"), V2Step::Rest],
            ]),
            Trigger::Nothing,
            Await,
            (RunState::Ok, 1, "started", 1, vec!["started"], 6_000),
        ),
        (
            "a report turn that fails ends the run on the reply before it",
            one(vec![
                started(&["toolu_1"]),
                vec![
                    wait(1_000),
                    state(false, None, &[]),
                    state(true, None, &[]),
                    text("no"),
                    refused,
                ],
            ]),
            Trigger::Nothing,
            Await,
            (RunState::Ok, 2, "started", 1, vec!["started"], 10),
        ),
        (
            "a parent message while the run waits goes as the next turn",
            v2_script(
                vec![],
                vec![
                    [started(&["toolu_1"]), vec![V2Step::Done]].concat(),
                    report("answered"),
                ],
            ),
            Trigger::Message,
            Await,
            // The list emptied with the turn: its report gets 30 s.
            (RunState::Ok, 2, "answered", 0, vec!["started"], 300),
        ),
        (
            "a steer a report turn takes late starts a turn of its own",
            held,
            Trigger::Message,
            Await,
            (RunState::Ok, 3, "steered", 0, vec!["started", "report"], 17),
        ),
        (
            "a cancel while the run waits stops it",
            // The second passes once the run took the idle, so it waits.
            one(vec![started(&["toolu_1"]), vec![wait(1_000), V2Step::Rest]]),
            Trigger::Cancel,
            Await,
            // The 200 ms cancel drain: no `idle` is owed.
            (RunState::Stopped, 1, "started", 0, vec![], 12),
        ),
        (
            "a daemon turn leaves its background work",
            one(vec![started(&["toolu_1"]), vec![V2Step::Rest]]),
            Trigger::Nothing,
            Leave,
            (RunState::Ok, 1, "started", 0, vec![], 0),
        ),
    ];
    for (case, script, trigger, background_work, expected) in cases {
        let (status, events, replies, kept) = keep_run(script, trigger, background_work).await;
        let notices = events
            .iter()
            .filter(|event| matches!(event, AttachmentEvent::Notice(_)))
            .count();
        // timing-ok: `kept` is tokio's paused clock (start_paused)
        assert_eq!(
            (
                status.state,
                status.turns,
                status.result.as_deref().unwrap_or_default(),
                notices,
                replies.iter().map(String::as_str).collect::<Vec<_>>(),
                kept
            ),
            (expected.0, expected.1, expected.2, expected.3, expected.4, expected.5),
            "{case}"
        );
    }
}

// Covers: a run stays open between turns while its host still owes it a
// message, however long that takes: the message goes as the next turn, whose
// reply is the run's answer. A host whose work ends without a message lets
// the run end on the reply it had. The budget of the agent's own work ending
// in a turn the agent started on its own ends neither while the host's work
// goes on, and ends the run once that is over, in the middle of the turn too.
// Once the turn took a message, it has no budget. Kills: a run that ends with
// its turn, so the result of work a served tool started is lost, and one that
// never ends.
// Owner: ACP v2 run boundary (the host's work).
#[tokio::test(start_paused = true)]
async fn v2_stays_while_its_host_owes_a_message() {
    use crate::cli_runtime::parent_messages::Owed;
    use std::sync::atomic::{AtomicBool, Ordering};

    let mut seen = Vec::new();
    let turn = |reply| vec![V2Step::Running, text(reply), idle()];
    // Its own turn, a second before the budget ends, goes on as `rest`.
    let own_turn = |rest: Vec<V2Step>| {
        let ended = Some(v2::StopReason::EndTurn);
        let mut steps = vec![
            V2Step::Running,
            text("started"),
            state(/*running*/ false, ended, &["build"]),
            wait(599_000),
            state(/*running*/ true, None, &["build"]),
        ];
        steps.extend(rest);
        steps
    };
    let past_budget = own_turn(vec![wait(10_000), text("built"), idle()]);
    let stalled = own_turn(vec![V2Step::Rest]);
    let steered = own_turn(vec![
        V2Step::AwaitSteer,
        wait(10_000),
        text("built, with it"),
        idle(),
    ]);
    // (the first turn, the host's message, when its work ends in ms)
    for (first, message, settles) in [
        (turn("started"), Some("the result"), 3_000_000),
        (turn("started"), None, 3_000_000),
        (past_budget, Some("the result"), 3_000_000),
        (stalled.clone(), None, 599_500),
        (stalled, None, 700_000),
        (steered, Some("the result"), 599_500),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (handle, mut inbox) = message_channel();
        let owes = Arc::new(AtomicBool::new(true));
        let (looked, changed) = tokio::sync::watch::channel(());
        let now = Arc::clone(&owes);
        inbox.stay_while(Owed {
            now: Arc::new(move || now.load(Ordering::Relaxed)),
            changed,
        });
        let script = v2_script(vec![], vec![first, turn("heard")]);
        let (client, agent) = Channel::duplex();
        let (fake, _record, _signals) = ScriptedAgent::new(script);
        let begun = tokio::time::Instant::now();
        let host = async {
            tokio::time::sleep(std::time::Duration::from_millis(settles)).await;
            if let Some(message) = message {
                handle.send(message.into()).unwrap();
            }
            owes.store(false, Ordering::Relaxed);
            looked.send_replace(());
        };
        let request = request(dir.path(), Some(inbox));
        let (ran, _agent, ()) = tokio::join!(
            run_on_channel(request, policy(dir.path(), None), client),
            fake.run(agent),
            host
        );
        ran.unwrap();
        let (status, _) = read_artifacts(dir.path());
        seen.push((status.state, status.result, begun.elapsed().as_secs()));
    }

    // timing-ok: tokio's paused clock (start_paused)
    assert_eq!(
        seen,
        vec![
            (RunState::Ok, Some("heard".to_owned()), 3_000),
            (RunState::Ok, Some("started".to_owned()), 3_000),
            (RunState::Ok, Some("heard".to_owned()), 3_000),
            (RunState::Ok, Some("started".to_owned()), 600),
            (RunState::Ok, Some("started".to_owned()), 700),
            // Once the build is off the list, 30 s for its report.
            (RunState::Ok, Some("built, with it".to_owned()), 639),
        ]
    );
}
