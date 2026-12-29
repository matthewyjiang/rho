use std::path::Path;

use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use crate::{
    acp_runtime::{
        policy::AcpProtocol,
        scripted_agent::{Script, ScriptedAgent, Signal, V2Script, V2Step},
        session::run_on_channel,
        test_support::{read_artifacts, request, TestPolicy, TEST_BUDGET},
    },
    cli_runtime::{
        after_compaction::{AfterCompaction, SHOWN},
        parent_messages::{frame_parent_message, message_channel},
        PromptKind,
    },
    run_artifacts::AttachmentEvent,
    subagent::RunState,
};

/// What the run's host has the agent told.
const REMINDER: &str = "read your brief again";

fn step(value: Value) -> V2Step {
    serde_json::from_value(value).unwrap()
}

fn compaction(id: &str, status: &str) -> V2Step {
    step(json!({"step": "update", "update": {
        "sessionUpdate": "compaction_update", "compactionId": id, "status": status,
    }}))
}

/// The agent says that compaction `id` completed.
fn done(id: &str) -> V2Step {
    compaction(id, "completed")
}

/// The agent's text or thought, as `update` says.
fn says(update: &str) -> V2Step {
    step(json!({"step": "update", "update": {
        "sessionUpdate": update, "messageId": "message",
        "content": {"type": "text", "text": "on it"},
    }}))
}

/// An update of the agent's tool call `id`, now `status`.
fn tool_call(id: &str, status: &str) -> V2Step {
    step(json!({"step": "update", "update": {
        "sessionUpdate": "tool_call_update", "toolCallId": id, "title": id, "status": status,
    }}))
}

/// The agent's tool call `kind`, run at once.
fn calls(kind: &str) -> V2Step {
    step(json!({"step": "update", "update": {
        "sessionUpdate": "tool_call_update", "toolCallId": kind, "title": kind,
        "kind": kind, "status": "completed",
    }}))
}

fn idle() -> V2Step {
    step(json!({"step": "idle", "stop_reason": {"stopReason": "end_turn"}}))
}

/// What came of one run.
#[derive(Debug, PartialEq)]
struct Ran {
    state: RunState,
    /// The texts of each prompt the agent heard.
    prompts: Vec<Vec<String>>,
    /// How many times clients were shown that the agent compacted, and that
    /// rho reminded it.
    shown: (usize, usize),
    /// Whether the reminder is left to the session's next run.
    owed: bool,
}

/// What the agent does with a message sent into its turn.
#[derive(PartialEq)]
enum Steers {
    Takes,
    Refuses,
    /// Takes it as the turn ends, as the next one.
    Holds,
}

/// What happens to a run as its agent waits.
#[derive(Clone, Copy)]
enum Act {
    Cancel,
    /// Its parent sends it a message.
    Send,
}

/// Runs the prompt `task`, recorded in a folder of its own, for the session
/// whose folder is `session`. Its agent plays `script`, and `act`, if set,
/// happens at the agent's wait of that index.
async fn run(session: &Path, script: V2Script, act: Option<(usize, Act)>) -> Ran {
    run_prompt(PromptKind::Message, session, script, act).await
}

/// [`run`], whose prompt is of `kind`.
async fn run_prompt(
    kind: PromptKind,
    session: &Path,
    script: V2Script,
    act: Option<(usize, Act)>,
) -> Ran {
    let owed = session.join("compacted");
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path();
    let (messages, inbox) = message_channel();
    let mut request = request(dir, Some(inbox));
    request.overrides.after_compaction = Some(AfterCompaction::new(REMINDER.into(), owed.clone()));
    request.overrides.prompt_kind = kind;
    let cancellation = request.cancellation.clone();
    let mut policy = TestPolicy::new(dir);
    policy.protocol = AcpProtocol::V2;
    let (client, agent) = agent_client_protocol::Channel::duplex();
    let (fake, record, mut signals) = ScriptedAgent::new(Script {
        v2: Some(script),
        ..Script::default()
    });
    tokio::time::timeout(TEST_BUDGET, async {
        let acting = async {
            let Some((mut waits, act)) = act else {
                return;
            };
            while let Some(signal) = signals.recv().await {
                if signal != Signal::Waiting {
                    continue;
                }
                if waits == 0 {
                    match act {
                        Act::Cancel => cancellation.cancel(),
                        Act::Send => messages.send("news".into()).unwrap(),
                    }
                    return;
                }
                waits -= 1;
            }
        };
        let (client, agent, ()) = tokio::join!(
            run_on_channel(request, policy, client),
            fake.run(agent),
            acting
        );
        client.unwrap();
        agent.unwrap();
    })
    .await
    .expect("ACP runtime/agent finished");
    let (status, events) = read_artifacts(dir);
    let reminded = AttachmentEvent::Notice(SHOWN.into());
    let compacted = AttachmentEvent::Notice(super::COMPACTED.into());
    let count = |wanted: &AttachmentEvent| events.iter().filter(|event| *event == wanted).count();
    let prompts = record
        .lock()
        .unwrap()
        .requests
        .iter()
        .filter(|request| request["method"] == "session/prompt")
        .map(|request| {
            request["params"]["prompt"]
                .as_array()
                .unwrap()
                .iter()
                .map(|block| block["text"].as_str().unwrap().to_owned())
                .collect()
        })
        .collect();
    Ran {
        state: status.state,
        prompts,
        shown: (count(&compacted), count(&reminded)),
        owed: owed.exists(),
    }
}

fn prompts(texts: &[&str]) -> Vec<Vec<String>> {
    texts.iter().map(|text| vec![(*text).to_owned()]).collect()
}

// Covers: a compaction sends the agent its host's message once, when it is
// in place (the agent says so again, or goes on with its turn), into the
// turn or as the next one, and leaves it to the session's next run if the
// turn ends before that; a compaction the agent runs
// into while it acts on that message sends no other, leaving it to the
// session's next run, until the agent changed a file or took
// another message.
// Owner: ACP v2 run boundary (compactions).
#[tokio::test]
async fn a_completed_compaction_reminds_the_agent_once() {
    // (case, turns, what the agent does with steers, prompts, shown, owed)
    let cases = [
        (
            "one that did not complete",
            vec![vec![
                V2Step::Running,
                compaction("a", "in_progress"),
                compaction("a", "failed"),
                compaction("b", "cancelled"),
                idle(),
            ]],
            Steers::Takes,
            prompts(&["task"]),
            (0, 0),
            false,
        ),
        (
            "completed twice",
            vec![vec![
                V2Step::Running,
                compaction("a", "in_progress"),
                done("a"),
                done("a"),
                V2Step::AwaitSteer,
                idle(),
            ]],
            Steers::Takes,
            prompts(&["task", REMINDER]),
            (1, 1),
            false,
        ),
        (
            "completed once, then text",
            vec![vec![
                V2Step::Running,
                done("a"),
                says("agent_message_chunk"),
                V2Step::AwaitSteer,
                idle(),
            ]],
            Steers::Takes,
            prompts(&["task", REMINDER]),
            (1, 1),
            false,
        ),
        (
            "completed once, then a thought",
            vec![vec![
                V2Step::Running,
                done("a"),
                says("agent_thought_chunk"),
                V2Step::AwaitSteer,
                idle(),
            ]],
            Steers::Takes,
            prompts(&["task", REMINDER]),
            (1, 1),
            false,
        ),
        (
            "completed once, then a tool call",
            vec![vec![
                V2Step::Running,
                done("a"),
                tool_call("next", "pending"),
                V2Step::AwaitSteer,
                idle(),
            ]],
            Steers::Takes,
            prompts(&["task", REMINDER]),
            (1, 1),
            false,
        ),
        (
            "earlier background work ends before it is in place",
            vec![vec![
                V2Step::Running,
                done("a"),
                tool_call("earlier", "completed"),
                idle(),
            ]],
            Steers::Takes,
            prompts(&["task"]),
            (1, 0),
            true,
        ),
        (
            "the turn ends before it is in place",
            vec![vec![V2Step::Running, done("a"), idle()]],
            Steers::Takes,
            prompts(&["task"]),
            (1, 0),
            true,
        ),
        (
            "again while it may be reading",
            vec![vec![
                V2Step::Running,
                done("a"),
                done("a"),
                V2Step::AwaitSteer,
                calls("other"),
                done("b"),
                done("b"),
                idle(),
            ]],
            Steers::Takes,
            prompts(&["task", REMINDER]),
            (2, 1),
            true,
        ),
        (
            "again after work",
            vec![vec![
                V2Step::Running,
                done("a"),
                done("a"),
                V2Step::AwaitSteer,
                calls("edit"),
                done("b"),
                done("b"),
                V2Step::AwaitSteer,
                idle(),
            ]],
            Steers::Takes,
            prompts(&["task", REMINDER, REMINDER]),
            (2, 2),
            false,
        ),
        (
            "again in the next turn it started",
            vec![
                vec![
                    V2Step::Running,
                    done("a"),
                    done("a"),
                    V2Step::AwaitSteer,
                    idle(),
                ],
                vec![V2Step::Running, done("b"), done("b"), idle()],
            ],
            Steers::Refuses,
            // Refused as a steer, then sent as a turn.
            prompts(&["task", REMINDER, REMINDER]),
            (2, 1),
            true,
        ),
        (
            "a reminder taken before the next one is in place",
            vec![
                vec![
                    V2Step::Running,
                    done("a"),
                    done("a"),
                    V2Step::AwaitSteer,
                    calls("edit"),
                    done("b"),
                    idle(),
                ],
                vec![done("b"), idle()],
            ],
            Steers::Holds,
            prompts(&["task", REMINDER]),
            (2, 1),
            false,
        ),
    ];
    for (case, turns, steers, prompts, shown, owed) in cases {
        let dir = tempfile::tempdir().unwrap();
        let script = V2Script {
            turns,
            refuse_steers: steers == Steers::Refuses,
            hold_steers: steers == Steers::Holds,
            ..V2Script::default()
        };
        assert_eq!(
            run(dir.path(), script, None).await,
            Ran {
                state: RunState::Ok,
                prompts,
                shown,
                owed
            },
            "{case}"
        );
    }
}

// Covers: another message, such as a background result, that the agent took
// after the reminder lets its next compaction remind it again.
// Owner: ACP v2 run boundary (compactions).
#[tokio::test]
async fn another_message_lets_a_compaction_remind_again() {
    let dir = tempfile::tempdir().unwrap();
    let script = V2Script {
        turns: vec![vec![
            V2Step::Running,
            done("a"),
            done("a"),
            V2Step::AwaitSteer,
            V2Step::AwaitSteer,
            done("b"),
            done("b"),
            V2Step::AwaitSteer,
            idle(),
        ]],
        ..V2Script::default()
    };
    assert_eq!(
        run(dir.path(), script, Some((1, Act::Send))).await,
        Ran {
            state: RunState::Ok,
            prompts: prompts(&["task", REMINDER, &frame_parent_message("news"), REMINDER]),
            shown: (2, 2),
            owed: false,
        }
    );
}

// Covers: a message the agent did not take, since its turn was cancelled or
// it refused the prompt that carried it, stays owed on disk, so the
// session's next run, in this daemon or the next, carries it with its
// prompt, once, and shows it; a run whose prompt is a command of the agent's
// leaves it owed.
// Owner: ACP v2 run boundary (compactions).
#[tokio::test]
async fn an_undelivered_reminder_goes_with_the_next_runs_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let cut_short = V2Script {
        turns: vec![vec![
            V2Step::Running,
            done("a"),
            done("a"),
            V2Step::AwaitSteer,
            V2Step::Hang,
        ]],
        // The steer stays unanswered until the cancel drops it.
        hold_steers: true,
        ..V2Script::default()
    };
    let answers = || V2Script {
        turns: vec![vec![V2Step::Running, idle()]],
        ..V2Script::default()
    };
    let first = run(dir.path(), cut_short, Some((1, Act::Cancel))).await;
    // An agent with no turn to play refuses its prompt.
    let refused = run(dir.path(), V2Script::default(), None).await;
    let compact = V2Script {
        turns: vec![vec![V2Step::Running, done("b"), done("b"), idle()]],
        ..V2Script::default()
    };
    let command = run_prompt(PromptKind::Command, dir.path(), compact, None).await;
    let second = run(dir.path(), answers(), None).await;
    let third = run(dir.path(), answers(), None).await;

    assert_eq!(
        [first, refused, command, second, third],
        [
            Ran {
                state: RunState::Stopped,
                prompts: prompts(&["task", REMINDER]),
                shown: (1, 0),
                owed: true,
            },
            Ran {
                state: RunState::Error,
                prompts: vec![vec![REMINDER.to_owned(), "task".to_owned()]],
                shown: (0, 1),
                owed: true,
            },
            Ran {
                state: RunState::Ok,
                prompts: prompts(&["task"]),
                shown: (1, 0),
                owed: true,
            },
            Ran {
                state: RunState::Ok,
                prompts: vec![vec![REMINDER.to_owned(), "task".to_owned()]],
                shown: (0, 1),
                owed: false,
            },
            Ran {
                state: RunState::Ok,
                prompts: prompts(&["task"]),
                shown: (0, 0),
                owed: false,
            },
        ]
    );
}
