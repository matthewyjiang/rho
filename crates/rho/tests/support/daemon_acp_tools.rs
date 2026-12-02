//! The tools of rho's a daemon session on Claude Code serves its agent over
//! the ACP connection, whose calls run as the session's own: in its mode,
//! and what they ask reaches the person as the session's input requests.
//! Each call shows clients the card a Rho session's call of the tool shows.

use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use rho_protocol::{
    methods::{SessionNewQueried, SessionSurfaceAction},
    AgentRuntime, ApprovalSource, Ask, Client, ClientEnvironment, InputAnswer, JobState, Operation,
    PermissionMode, SessionEvent, SessionId, SessionSetup, SessionSurfaceActionParams, Surfaces,
    ToolCallId, ToolCallUpdate, ToolContent, ToolStatus,
};

use super::{
    answer, fake_claude_journal, fake_claude_playing, journaled, new_claude_session, next_input,
    on_antigravity, prompt, settled_job, Follower, Part, Sandbox,
};

/// Tools the session serves Claude Code, and tools it must not: rho's own
/// loop's, those whose news needs a wake, and those the agent has its own
/// of.
const SERVED: [&str; 8] = [
    "questionnaire",
    "process",
    "agent",
    "agents",
    "sessions",
    "workflow",
    "rho",
    "skill",
];
const WITHHELD: [&str; 7] = [
    "codemode",
    "tool_search",
    "watch_pull_request",
    "todo",
    "web_search",
    "read",
    "bash",
];

/// The text of an MCP `tools/call` reply the agent heard, and whether it
/// is an error.
fn call_result(reply: &Value) -> (String, bool) {
    let result = &reply["result"];
    let text = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| block["text"].as_str())
        .collect();
    (text, result["isError"] == json!(true))
}

// Covers: a Claude Code session a person opened in Supervised serves the
// agent rho's tools over the connection, without rho's own loop's tools.
// A served `questionnaire` call reaches the person as the session's
// question, named by the agent's tool call, and their answer goes back as
// the call's result. A served `process` start needs approval in
// Supervised: it waits, unstarted, on the person's approval, then runs.
// Owner: daemon sessions on an external runtime (served tools).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_session_serves_rhos_tools_as_its_own_calls() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_tools.json");
    sandbox.set_permission_mode("supervised");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let journal = fake_claude_journal(&sandbox);
    let started = sandbox.workspace.join("served-go");

    prompt(&client, &session, "Go.", &environment).await;
    let question = next_input(&mut follower).await;
    let picked = [("color".to_owned(), vec!["Blue".to_owned()])].into();
    answer(
        &client,
        &session,
        &question,
        InputAnswer::Answers { answers: picked },
    )
    .await;
    let approval = next_input(&mut follower).await;
    // The call waits on the approval: it has not run, and the agent heard
    // no reply to it.
    let waiting = (
        started.exists(),
        journaled(&journal, "mcp/message", Part::Reply).len(),
    );
    answer(&client, &session, &approval, InputAnswer::AllowOnce).await;
    let state = settled_job(&sandbox, &client, &session).await.state;
    let replies = journaled(&journal, "mcp/message", Part::Reply);
    let listed: Vec<String> = replies[1]["result"]["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect();
    let (answered, _) = call_result(&replies[2]);
    let answered: Value = serde_json::from_str(&answered).expect("the answers are JSON");
    // A start that is no error spawned the command.
    let (_, run_failed) = call_result(&replies[3]);
    let questions: Vec<String> = match &question.ask {
        Ask::Question(ask) => ask.questions.iter().map(|q| q.id.clone()).collect(),
        other => panic!("expected questions, saw {other:?}"),
    };
    let approved = match &approval.ask {
        Ask::Approval(ask) => match &ask.operation {
            Operation::RunProcess { shell_command, .. } => {
                (ask.source.clone(), shell_command.clone())
            }
            other => panic!("expected a process to run, saw {other:?}"),
        },
        other => panic!("expected an approval, saw {other:?}"),
    };

    assert_eq!(
        (
            SERVED.map(|name| listed.iter().any(|listed| listed == name)),
            WITHHELD.map(|name| listed.iter().any(|listed| listed == name)),
            (question.tool_call, questions),
            answered["answers"].clone(),
            (approval.tool_call, approved),
            waiting,
            (run_failed, state),
        ),
        (
            [true; 8],
            [false; 7],
            (
                Some(ToolCallId::new("toolu_rho_ask")),
                vec!["color".to_owned()]
            ),
            json!([{"id": "color", "answer": "Blue"}]),
            (
                Some(ToolCallId::new("toolu_rho_run")),
                (
                    ApprovalSource::BuiltInTool {
                        name: "process".into()
                    },
                    Some("touch served-go".to_owned()),
                ),
            ),
            // Discovery, the listing and the questionnaire's answer.
            (false, 3),
            (false, JobState::Completed),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a Claude Code session a person opened in Plan serves rho's tools
// in the mode the agent leaves plan mode for, from the moment the person
// approves its plan: in the same turn, a served `process` start asks for
// approval, as Supervised does, rather than being denied as in Plan, and
// starts once approved. A start that is no error spawned the command; the
// turn does not wait for it to finish.
// Owner: daemon sessions on an external runtime (served tools' mode).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn served_tools_follow_an_approved_plan_exit_within_the_turn() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_tools_plan.json");
    sandbox.set_permission_mode("plan");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let journal = fake_claude_journal(&sandbox);

    prompt(&client, &session, "Plan it, then go.", &environment).await;
    let plan = next_input(&mut follower).await;
    let leaves_for = match &plan.ask {
        Ask::PlanApproval(ask) => ask.modes.clone(),
        other => panic!("expected a plan approval, saw {other:?}"),
    };
    answer(
        &client,
        &session,
        &plan,
        InputAnswer::ApprovePlan {
            mode: PermissionMode::Supervised,
            feedback: None,
        },
    )
    .await;
    let approval = next_input(&mut follower).await;
    answer(&client, &session, &approval, InputAnswer::AllowOnce).await;
    let state = settled_job(&sandbox, &client, &session).await.state;
    let replies = journaled(&journal, "mcp/message", Part::Reply);
    let (_, run_failed) = call_result(&replies[2]);
    let approved = match &approval.ask {
        Ask::Approval(ask) => match &ask.operation {
            Operation::RunProcess { shell_command, .. } => {
                (ask.source.clone(), shell_command.clone())
            }
            other => panic!("expected a process to run, saw {other:?}"),
        },
        other => panic!("expected an approval, saw {other:?}"),
    };

    assert_eq!(
        (
            (plan.tool_call, leaves_for),
            (approval.tool_call, approved),
            (run_failed, state),
        ),
        (
            (
                Some(ToolCallId::new("toolu_plan")),
                vec![PermissionMode::Supervised]
            ),
            (
                Some(ToolCallId::new("toolu_rho_run")),
                (
                    ApprovalSource::BuiltInTool {
                        name: "process".into()
                    },
                    Some("touch served-planned".to_owned()),
                ),
            ),
            (false, JobState::Completed),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// The setup of a client that draws A2UI surfaces.
fn drawing() -> SessionSetup {
    SessionSetup {
        surfaces: Surfaces::Drawn,
        ..SessionSetup::default()
    }
}

/// A daemon session on Claude Code, opened by a person from `environment`
/// on a client that draws surfaces.
async fn new_drawn_claude_session(
    sandbox: &Sandbox,
    client: &Client,
    environment: ClientEnvironment,
) -> SessionId {
    let mut opening = on_antigravity(sandbox, environment, /*parent*/ None);
    opening.runtime = Some(AgentRuntime::ClaudeCli);
    opening.params.setup = drawing();
    client
        .request::<SessionNewQueried>(&opening)
        .await
        .expect("the agent's session opens")
        .session
}

/// The updates of call `id` among `events`.
fn updates_of(id: &str, events: &[(rho_protocol::Seq, SessionEvent)]) -> Vec<ToolCallUpdate> {
    let id = ToolCallId::new(id);
    events
        .iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::ToolCall(update) if update.id == id => Some((**update).clone()),
            _ => None,
        })
        .collect()
}

/// The surface `update` shows, if any.
fn surface_of(update: &ToolCallUpdate) -> Option<&ToolContent> {
    update
        .content
        .iter()
        .flatten()
        .find(|content| matches!(content, ToolContent::Surface { .. }))
}

/// A2UI's `action` message for the button of the surface `shown`, whose id
/// its `messages` give.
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

// Covers: a served call shows clients the card a Rho session's call of the
// tool shows, under the agent's tool call id, and never the agent's own
// card for it, nor its title or result, even for a call that returns at
// once and whose end the agent sends as its very next message: the run
// draws what the call drew before it reads that message. The call's end
// shows its result, as a Rho session's does. The session's journal keeps
// those cards, which a reopen after a daemon restart replays as they went
// out live. A served `ui` call that waits shows its surface to a client
// that draws surfaces, and that client's action on it is what the agent
// hears back.
// Owner: daemon sessions on an external runtime (served calls' cards).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_served_call_shows_rhos_card_and_a_waiting_ui_call_takes_the_action() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_tools_ui.json");
    // `ui` asks no approval, even where each tool call asks one.
    sandbox.set_permission_mode("supervised");
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = new_drawn_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut live, _) =
        Follower::attach_with_setup(&sandbox, &session, Vec::new(), None, drawing()).await;
    let journal = fake_claude_journal(&sandbox);

    prompt(&client, &session, "Ask me.", &environment).await;
    live.read_until(|event| {
        matches!(event, SessionEvent::ToolCall(update)
            if update.id == ToolCallId::new("toolu_rho_ui") && surface_of(update).is_some())
    })
    .await;
    let shown = updates_of("toolu_rho_ui", &live.events)
        .iter()
        .find_map(|update| surface_of(update).cloned())
        .expect("the call showed its surface");
    let action = pressed(&shown);
    client
        .request::<SessionSurfaceAction>(&SessionSurfaceActionParams {
            session: session.clone(),
            surface: "merge".to_owned(),
            action: action.clone(),
            data_model: None,
        })
        .await
        .expect("the waiting call takes the action");
    live.read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let state = settled_job(&sandbox, &client, &session).await.state;
    // No call waits on the surface now, and nothing would deliver the
    // action to the agent later.
    let unawaited = client
        .request::<SessionSurfaceAction>(&SessionSurfaceActionParams {
            session: session.clone(),
            surface: "merge".to_owned(),
            action: action.clone(),
            data_model: None,
        })
        .await;
    let events = live.leave().await;
    let shown_live = updates_of("toolu_rho_ui", &events);
    let fast = updates_of("toolu_rho_rho", &events);
    let texts = |updates: &[ToolCallUpdate]| -> Vec<String> {
        updates
            .iter()
            .flat_map(|update| update.content.iter().flatten())
            .filter_map(|content| match content {
                ToolContent::Text { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    let fast_texts = texts(&fast);
    // Killed, as a crash would: the next daemon reopens the session from
    // its file and its journal.
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let _client = sandbox.start_daemon("tool-call").await;
    let (mut reopened, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        reopened.read_until(|_| true).await;
    }
    let replayed = updates_of("toolu_rho_ui", &reopened.leave().await);
    let replies = journaled(&journal, "mcp/message", Part::Reply);
    let (heard, failed) = call_result(&replies[2]);

    assert_eq!(
        (
            state,
            (serde_json::from_str::<Value>(&heard).ok(), failed),
            // The agent's card is titled with the agent's name for the call.
            shown_live
                .iter()
                .any(|update| update.title.as_deref() == Some("mcp__rho__ui")),
            // Opened by the served call's start, with its card.
            shown_live
                .first()
                .map(|update| (update.status, update.display.is_some())),
            shown_live
                .iter()
                .filter_map(|update| update.status)
                .next_back(),
            replayed,
            // Refused, rather than queued for a turn that never takes it.
            unawaited.is_err(),
            (
                fast.iter()
                    .any(|update| update.title.as_deref() == Some("mcp__rho__rho")),
                fast.first()
                    .map(|update| (update.status, update.display.is_some())),
                fast.iter().filter_map(|update| update.status).next_back(),
                // rho's result shows; the agent's does not.
                !fast_texts.is_empty(),
                fast_texts
                    .iter()
                    .any(|text| text == "the agent's own result"),
            ),
        ),
        (
            JobState::Completed,
            (Some(action["action"].clone()), false),
            false,
            Some((Some(ToolStatus::InProgress), true)),
            Some(ToolStatus::Completed),
            shown_live.clone(),
            true,
            (
                false,
                Some((Some(ToolStatus::InProgress), true)),
                Some(ToolStatus::Completed),
                true,
                false,
            ),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
