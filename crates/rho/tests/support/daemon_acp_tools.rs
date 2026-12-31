//! The tools of rho's a daemon session on Claude Code serves its agent over
//! the ACP connection, whose calls run as the session's own: in its mode,
//! and what they ask reaches the person as the session's input requests.
//! Each call shows clients the card a Rho session's call of the tool shows.
//! The results of the background work they start reach the agent while a
//! turn runs, as a follow-up turn as it ends, or ahead of its next prompt;
//! where the session's client takes the daemon's turns, in a turn the
//! daemon starts on its own once the session sits idle.

use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use rho_a2ui::{AllowedMessage, Catalog, Express, Framing, PromptOptions};
use rho_protocol::{
    methods::{
        SessionAttach, SessionDelete, SessionNewQueried, SessionSurfaceAction, TriggersSave,
    },
    AnswerStop, ApprovalSource, Ask, BackgroundStatus, BuildId, Client, ClientEnvironment,
    DeleteWork, IdleWake, InputAnswer, JobState, Operation, PermissionMode, PlanEntry, PlanStatus,
    ProtocolVersion, SessionAttachParams, SessionDeleteParams, SessionEvent, SessionId,
    SessionSetup, SessionSurfaceActionParams, SubagentRef, Surfaces, ToolCallId, ToolCallUpdate,
    ToolContent, ToolStatus, Trigger, TriggerTarget, TriggersSaveParams, TurnOutcome,
    VersionMismatch, PROTOCOL_VERSION,
};

use super::{
    answer, conversation, fake_antigravity_journal, fake_antigravity_playing, fake_claude_journal,
    fake_claude_playing, journaled, new_claude_session, next_input, on_antigravity, on_claude_code,
    prompt, settled_job, Follower, Part, Sandbox,
};

/// Tools the session declares to Claude Code, and tools it must not: those
/// left to scripts, those whose news needs a wake, and those the agent has
/// its own of.
const SERVED: [&str; 8] = [
    "questionnaire",
    "process",
    "agent",
    "agents",
    "sessions",
    "codemode",
    "tool_search",
    "skill",
];
const WITHHELD: [&str; 6] = [
    "workflow",
    "rho",
    "watch_pull_request",
    "web_search",
    "read_file",
    "bash",
];
/// Tools only agy is declared, which has none of its own for them.
const AGY_ALONE: [&str; 2] = ["fetch_content", "todo"];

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

/// A FIFO named `gate` in `sandbox`'s workspace: a served process that
/// reads it (`cat gate`) runs until the test writes it, so it ends only
/// after the turn that started it, and nothing it leaves races the turn's
/// end.
fn gate(sandbox: &Sandbox) -> std::path::PathBuf {
    let gate = sandbox.workspace.join("gate");
    let made = std::process::Command::new("mkfifo")
        .arg(&gate)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo makes the gate");
    gate
}

// Covers: a Claude Code session a person opened in Supervised serves the
// agent rho's tools over the connection, the rare ones and those it has its
// own of left to `codemode`.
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
    let gate = gate(&sandbox);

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
    // The process ends after the turn, so its exit waits for a next turn.
    std::fs::write(&gate, "go\n").expect("the served process reads the gate");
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
            (
                WITHHELD.map(|name| listed.iter().any(|listed| listed == name)),
                AGY_ALONE.map(|name| listed.iter().any(|listed| listed == name)),
            ),
            (question.tool_call, questions),
            answered["answers"].clone(),
            (approval.tool_call, approved),
            waiting,
            (run_failed, state),
        ),
        (
            [true; 8],
            ([false; 6], [false; 2]),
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
                    Some("cat gate > served-go".to_owned()),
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

// Covers: an Antigravity session a person opened serves agy rho's tools
// over the stdio bridge: agy's MCP client, the stdio server the session
// declared (rho relaying to the turn's endpoint with the turn's token),
// discovers rho's server in the revision agy speaks and lists them; a
// served `questionnaire` call reaches the person as the session's question,
// named by agy's announced tool call though agy's MCP call names none, and
// their answer goes back as the call's result. The Express notation, which
// is longer than agy keeps of a result, comes back whole over two `ui`
// calls. Kills: agy served none (no
// stdio server declared, so no replies), the relay or its token broken (the
// listing closed), discovery not offering agy's revision, the question
// named by no tool call or another, the answer lost.
// Owner: daemon sessions on an external runtime (served tools over stdio).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_session_serves_rhos_tools_over_the_stdio_bridge() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session_tools.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let mut opening = on_antigravity(&sandbox, environment.clone(), /*parent*/ None);
    opening.params.setup = drawing();
    let session = client
        .request::<SessionNewQueried>(&opening)
        .await
        .expect("the agent's session opens")
        .session;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let journal = fake_antigravity_journal(&sandbox);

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
    let state = settled_job(&sandbox, &client, &session).await.state;
    let replies = journaled(&journal, "stdio/mcp", Part::Reply);
    // Discovery, the listing, the questionnaire's answer and the Express
    // notation's two parts.
    assert_eq!(
        replies.len(),
        5,
        "{replies:#?}\nlog:\n{}",
        sandbox.isolated.daemon_log()
    );
    let offers_agys_revision = replies[0]["result"]["supportedVersions"]
        .as_array()
        .is_some_and(|versions| versions.contains(&json!("2026-07-28")));
    let listed: Vec<String> = replies[1]["result"]["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect();
    let (answered, failed) = call_result(&replies[2]);
    let answered: Value = serde_json::from_str(&answered).unwrap_or_default();
    let (first, first_failed) = call_result(&replies[3]);
    let (second, second_failed) = call_result(&replies[4]);
    // The first part ends with a line that says how to get the second.
    let first = first.rsplit_once("\n[Part ").map_or("", |(text, _)| text);
    let ui = replies[1]["result"]["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|tool| tool["name"] == "ui")
        .expect("the session serves `ui`");
    let offers_parts = ui["inputSchema"]["properties"]["part"].is_object();
    let notation = (
        served_notation(&format!("{first}{second}")),
        first_failed,
        second_failed,
    );

    assert_eq!(
        (
            offers_agys_revision,
            listed.iter().any(|listed| listed == "questionnaire"),
            (
                WITHHELD.map(|name| listed.iter().any(|listed| listed == name)),
                AGY_ALONE.map(|name| listed.iter().any(|listed| listed == name)),
            ),
            question.tool_call,
            (answered["answers"].clone(), failed),
            (offers_parts, notation),
            state,
        ),
        (
            true,
            true,
            ([false; 6], [true; 2]),
            Some(ToolCallId::new("call_rho_ask")),
            (json!([{"id": "color", "answer": "Blue"}]), false),
            (true, (true, false, false)),
            JobState::Completed,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a Claude Code session a person opened in Plan serves rho's tools
// in the mode the agent leaves plan mode for, from the moment the person
// approves its plan: in the same turn, a served `process` start asks for
// approval, as Supervised does, rather than being denied as in Plan, and
// starts once approved, scripts find rho's file and shell tools, which Plan
// keeps from them but for those that read, and a trigger the agent adds keeps Supervised, not
// Plan. A start that is no error spawned the command; the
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
    let gate = gate(&sandbox);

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
    // As the agent's shell sends it, still in the turn.
    let target = TriggerTarget::Workspace {
        path: sandbox.workspace.clone(),
    };
    let trigger = TriggersSaveParams::new(Trigger::new("planned", "Look.", target))
        .asked_by(Some(session.clone()));
    client.request::<TriggersSave>(&trigger).await.unwrap();
    let triggers = sandbox.isolated.rho_home().join("daemon/triggers.json");
    let triggers: Value = serde_json::from_slice(&std::fs::read(triggers).unwrap()).unwrap();
    let kept = triggers["triggers"][0]["max_mode"].clone();
    answer(&client, &session, &approval, InputAnswer::AllowOnce).await;
    let state = settled_job(&sandbox, &client, &session).await.state;
    // The process ends after the turn, so its exit waits for a next turn.
    std::fs::write(&gate, "go\n").expect("the served process reads the gate");
    let replies = journaled(&journal, "mcp/message", Part::Reply);
    // What a script found in Plan, and then in Supervised.
    let found = [&replies[2], &replies[3]].map(|reply| call_result(reply).0);
    let (_, run_failed) = call_result(&replies[4]);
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
            kept,
            found,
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
                    Some("cat gate > served-planned".to_owned()),
                ),
            ),
            json!("supervised"),
            [
                r#"["read_file","workflow"]"#.to_owned(),
                r#"["bash","read_file","workflow"]"#.to_owned(),
            ],
            (false, JobState::Completed),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: what a script of the agent's calls through the served `codemode`
// runs as its direct calls do. In Supervised each `bash` call asks the
// person: denied, the call fails in the script and its command never runs;
// allowed, it runs. A question a script asks reaches the person under the
// script's call, and the answer goes back into the script. A surface a
// script shows reaches the person on a card of its own, and takes their
// action. A tool left to
// scripts is refused when called directly. Kills: nested calls run without
// the session's policy or approvals, a script's surface shown nowhere (its
// wait never ends), and lazy tools callable around the list.
// Owner: daemon sessions on an external runtime (scripts' calls).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scripts_calls_ask_the_person_as_direct_ones_do() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_tools_script.json");
    sandbox.set_permission_mode("supervised");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_drawn_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut follower, _) =
        Follower::attach_with_setup(&sandbox, &session, Vec::new(), None, drawing()).await;
    let journal = fake_claude_journal(&sandbox);

    prompt(&client, &session, "Go.", &environment).await;
    let mut asked = Vec::new();
    for decision in [InputAnswer::Deny { reason: None }, InputAnswer::AllowOnce] {
        let approval = next_input(&mut follower).await;
        asked.push(match &approval.ask {
            Ask::Approval(ask) => match &ask.operation {
                Operation::RunProcess { shell_command, .. } => shell_command.clone(),
                other => panic!("expected a command to run, saw {other:?}"),
            },
            other => panic!("expected an approval, saw {other:?}"),
        });
        answer(&client, &session, &approval, decision).await;
    }
    let question = next_input(&mut follower).await;
    let picked = [("color".to_owned(), vec!["Blue".to_owned()])].into();
    answer(
        &client,
        &session,
        &question,
        InputAnswer::Answers { answers: picked },
    )
    .await;
    let showed = |event: &SessionEvent| match event {
        SessionEvent::ToolCall(update) => {
            surface_of(update).map(|shown| (update.id.clone(), shown.clone()))
        }
        _ => None,
    };
    follower.read_until(|event| showed(event).is_some()).await;
    let (surface_call, surface) = follower
        .events
        .iter()
        .find_map(|(_, event)| showed(event))
        .expect("the script's `ui` call showed its surface");
    client
        .request::<SessionSurfaceAction>(&SessionSurfaceActionParams {
            session: session.clone(),
            surface: "merge".to_owned(),
            action: pressed(&surface),
            data_model: None,
        })
        .await
        .expect("the waiting call takes the action");
    let state = settled_job(&sandbox, &client, &session).await.state;
    // Discovery and the listing, then the script and the direct call.
    let replies = journaled(&journal, "mcp/message", Part::Reply);
    let (returned, failed) = call_result(&replies[2]);

    assert_eq!(
        (
            asked,
            question.tool_call,
            surface_call == ToolCallId::new("toolu_rho_script"),
            (serde_json::from_str::<Value>(&returned).ok(), failed),
            ["denied", "ran", "direct"].map(|file| sandbox.workspace.join(file).exists()),
            replies[3]["error"]["message"].clone(),
            state,
        ),
        (
            vec![
                Some("touch denied".to_owned()),
                Some("touch ran".to_owned())
            ],
            Some(ToolCallId::new("toolu_rho_script")),
            false,
            (
                Some(json!([true, false, false, [{"id": "color", "answer": "Blue"}]])),
                false
            ),
            [false, true, false],
            json!("Unknown tool: bash"),
            JobState::Completed,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// The plans among `events`, in order, and whether a card shows a `todo`
/// call of agy's.
fn plans(events: &[(rho_protocol::Seq, SessionEvent)]) -> (Vec<Vec<PlanEntry>>, bool) {
    let plans = events
        .iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::Plan { entries } => Some(entries.clone()),
            _ => None,
        })
        .collect();
    (plans, !updates_of("call_rho_todo", events).is_empty())
}

// Covers: the checklist agy keeps with the served `todo` is the session's
// plan, and draws no card of its own; once a daemon restart reopened the
// session, a call in a script still changes single items of it, and the
// plan shows the change. Kills: agy's checklist shown nowhere or twice, a
// script's change missed, and the checklist lost with the daemon (the
// update names an item no list holds).
// Owner: daemon sessions on an external runtime (served checklist).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_checklist_is_the_sessions_plan_across_a_restart() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session_tools_todo.json");
    sandbox.set_permission_mode("bypass");
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let opening = on_antigravity(&sandbox, environment.clone(), /*parent*/ None);
    let session = client
        .request::<SessionNewQueried>(&opening)
        .await
        .expect("the agent's session opens")
        .session;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    prompt(&client, &session, "Go.", &environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let first = plans(&follower.leave().await);
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    let (mut follower, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    prompt(&client, &session, "Go on.", &environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let (reopened, _) = plans(&follower.leave().await);

    let plan = |read| {
        vec![
            PlanEntry {
                content: "Read".to_owned(),
                status: read,
            },
            PlanEntry {
                content: "Write".to_owned(),
                status: PlanStatus::Pending,
            },
        ]
    };
    assert_eq!(
        (first, reopened.last()),
        (
            (vec![plan(PlanStatus::InProgress)], false),
            Some(&plan(PlanStatus::Completed)),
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
pub(super) async fn new_drawn_claude_session(
    sandbox: &Sandbox,
    client: &Client,
    environment: ClientEnvironment,
) -> SessionId {
    let mut opening = on_claude_code(sandbox, environment, /*parent*/ None);
    opening.params.setup = drawing();
    client
        .request::<SessionNewQueried>(&opening)
        .await
        .expect("the agent's session opens")
        .session
}

/// Neither external runtime offers the masked secret prompt. Its guidance
/// must leave the full catalog notation intact.
fn served_notation(text: &str) -> bool {
    text.strip_suffix(&express_notation())
        .is_some_and(|guidance| !guidance.trim().is_empty() && !guidance.contains("request_secret"))
}

/// The Express notation for the surfaces a `ui` call can show.
fn express_notation() -> String {
    Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()])
        .expect("the catalogs compile")
        .prompt(&PromptOptions {
            framing: Framing::Bare,
            allowed: Some(vec![
                AllowedMessage::CreateSurface,
                AllowedMessage::UpdateComponents,
                AllowedMessage::UpdateDataModel,
                AllowedMessage::DeleteSurface,
            ]),
            examples: Vec::new(),
        })
        .expect("the notation renders")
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
// out live, and its surfaces take actions again. A question marked on one
// counts on the session's job from the turn's end until the user acts on
// it, and again right after the reopen, which lost the action. A served
// `ui` call that waits shows its surface to a client that draws surfaces,
// and that client's action on it is what the agent hears back. The agent's
// instructions leave out the Express notation:
// `tools/list` offers `notation`, and a call with it returns the notation
// whole and shows no surface.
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
    let ended = settled_job(&sandbox, &client, &session).await;
    // No call waits on the surface now: the action waits for the session's
    // next turn, which delivers it.
    let queued = client
        .request::<SessionSurfaceAction>(&SessionSurfaceActionParams {
            session: session.clone(),
            surface: "merge".to_owned(),
            action: action.clone(),
            data_model: None,
        })
        .await;
    let acted_on = settled_job(&sandbox, &client, &session).await.waiting;
    let events = live.leave().await;
    let shown_live = updates_of("toolu_rho_ui", &events);
    let fast = updates_of("toolu_rho_search", &events);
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
    let client = sandbox.start_daemon("tool-call").await;
    let (mut reopened, attached) =
        Follower::attach_with_setup(&sandbox, &session, Vec::new(), None, drawing()).await;
    for _ in 0..attached.replay_events {
        reopened.read_until(|_| true).await;
    }
    let waits_again = settled_job(&sandbox, &client, &session).await.waiting;
    // The replay shows the surface, so an action on it is taken.
    let after_reopen = client
        .request::<SessionSurfaceAction>(&SessionSurfaceActionParams {
            session: session.clone(),
            surface: "merge".to_owned(),
            action: action.clone(),
            data_model: None,
        })
        .await;
    let replayed = updates_of("toolu_rho_ui", &reopened.leave().await);
    let replies = journaled(&journal, "mcp/message", Part::Reply);
    let (heard, failed) = call_result(&replies[2]);
    let (notation, notation_failed) = call_result(&replies[4]);
    let ui = replies[1]["result"]["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|tool| tool["name"] == "ui")
        .expect("the session serves `ui`");
    let instructions = journaled(&journal, "session/new", Part::Param("_meta"));
    let instructions = instructions[0]["systemPrompt"]["append"]
        .as_str()
        .expect("the session starts with rho's instructions");

    // Counted with the time it had before: nothing is new after a reopen.
    assert_eq!(ended.waiting.map(|waiting| waiting.count), Some(1));
    assert_eq!([acted_on, waits_again], [None, ended.waiting]);
    assert_eq!(
        (
            instructions.contains(&express_notation()),
            ui["inputSchema"]["properties"]["notation"]["type"].clone(),
            (served_notation(&notation), notation_failed),
            updates_of("toolu_rho_notation", &events)
                .iter()
                .any(|update| surface_of(update).is_some()),
        ),
        (false, json!("boolean"), (true, false), false),
    );
    assert_eq!(
        (
            ended.state,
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
            queued.is_ok(),
            after_reopen.map(|_| ()).map_err(|error| error.to_string()),
            (
                fast.iter()
                    .any(|update| update.title.as_deref() == Some("mcp__rho__tool_search")),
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
            Ok(()),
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

/// The subagent the last update of call `toolu_rho_agent` among `events`
/// that shows one names.
fn linked_subagent<'a>(events: impl IntoIterator<Item = &'a SessionEvent>) -> Option<SubagentRef> {
    let id = ToolCallId::new("toolu_rho_agent");
    events
        .into_iter()
        .filter_map(|event| match event {
            SessionEvent::ToolCall(update) if update.id == id => update
                .content
                .iter()
                .flatten()
                .find_map(|content| match content {
                    ToolContent::Subagent(subagent) => Some(subagent.clone()),
                    _ => None,
                }),
            _ => None,
        })
        .last()
}

// Covers: a Claude Code session's served `agent` call ends showing the
// subagent it started, with the run's own session and titled by its task,
// as a Rho session's `agent` call does, under the agent's tool call id,
// which is the id the served tool started the run under; a reopen after a
// daemon restart replays the same subagent from the session's journal.
// Kills: served cards that link nothing (`CallCard::finished` without its
// link), and a served call run under an id of its own rather than the
// agent's (`ToolHostCall::new(..)` without `.with_id(id)` in
// `acp_tools/calls.rs`), whose run no card's id finds.
// Owner: daemon sessions on an external runtime (served calls' cards).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_served_agent_call_links_its_subagent_live_and_on_replay() {
    let sandbox = Sandbox::new();
    sandbox.agent_on_rho();
    let environment = fake_claude_playing(&sandbox, "session_tools_agent.json");
    sandbox.set_permission_mode("supervised");
    std::fs::write(sandbox.workspace.join("gate"), "go\n").unwrap();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    prompt(&client, &session, "Delegate.", &environment).await;
    // The Rho child waits on Claude's session for permission to run `cat gate`.
    let approval = next_input(&mut live).await;
    let state = settled_job(&sandbox, &client, &session).await.state;
    answer(&client, &session, &approval, InputAnswer::AllowOnce).await;
    live.read_until(|event| match event {
        SessionEvent::Background { work } => work
            .iter()
            .any(|work| work.status == BackgroundStatus::Completed),
        _ => false,
    })
    .await;
    let shown = linked_subagent(live.leave().await.iter().map(|(_, event)| event));
    assert!(matches!(approval.ask, Ask::Approval(_)));
    assert_eq!(
        approval.subagent.as_ref().map(|child| &child.run),
        shown.as_ref().map(|child| &child.run)
    );
    // Killed, as a crash would: the next daemon reopens the session from
    // its file and its journal.
    drop(client);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let _client = sandbox.start_daemon("tool-call").await;
    let on_replay = linked_subagent(&replayed(&sandbox, &session).await);

    assert_eq!(
        (
            state,
            shown
                .as_ref()
                .map(|subagent| (subagent.session.is_some(), subagent.title.clone())),
            on_replay,
        ),
        (
            JobState::Completed,
            Some((
                true,
                // The subagent's title is its first model turn's text: in
                // the `tool-call` fixture mode, the call it makes.
                Some(
                    r#"{"id":"wait","name":"bash","arguments":{"command":"cat gate"}}"#.to_owned()
                ),
            )),
            shown.clone(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// The id of the process a served `process` start's MCP `reply` started.
fn started_process(reply: &Value) -> String {
    let (text, _) = call_result(reply);
    text.lines()
        .find_map(|line| line.strip_prefix("process_id: "))
        .unwrap_or_else(|| panic!("the start names its process: {text}"))
        .to_owned()
}

/// How many cards titled `title` `events` show.
fn cards_titled(events: &[(rho_protocol::Seq, SessionEvent)], title: &str) -> usize {
    events
        .iter()
        .filter(
            |(_, event)| matches!(event, SessionEvent::Card { title: shown, .. } if shown == title),
        )
        .count()
}

/// The text blocks of each of `entries`, steers' or prompts' `prompt`
/// params, in order.
fn prompt_blocks(entries: &[Value]) -> Vec<Vec<String>> {
    entries
        .iter()
        .map(|blocks| {
            blocks
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|block| block["text"].as_str().map(str::to_owned))
                .collect()
        })
        .collect()
}

// Covers: background work a Claude Code session's agent starts with a
// served `process` reaches the agent. A task that exits while the turn runs
// is steered into that turn, framed as rho's background results, and its
// card shows once; one that exits after the turn ended waits for the next
// turn, whose prompt carries it as a content block of its own ahead of the
// person's text, its card showing once more; neither is delivered twice.
// Kills: daemon ACP turns without a message inbox or delivery pump (the
// agent waits on a steer that never comes), a steered result never
// committed (the next prompt carries it again), the next turn's prompt
// dropping what waits or running it into the person's text with no end,
// and cards shown both by the run's journal and by the daemon. While the
// work runs, a delete that refuses on background work is refused; once it
// ended with its result undelivered, nothing holds a daemon upgrade, since
// nothing would wake the session to deliver it; nor does the daemon start a
// turn for it, as for a session whose client takes the daemon's turns (the
// agent would hear three prompts).
// Owner: daemon sessions on an external runtime (background delivery).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn served_background_results_reach_the_agent_mid_turn_and_at_the_next_turn() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_tools_background.json");
    sandbox.set_permission_mode("bypass");
    // The second process blocks reading it until the test writes it.
    let gate = gate(&sandbox);
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let journal = fake_claude_journal(&sandbox);

    prompt(&client, &session, "Start the work.", &environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let first_state = settled_job(&sandbox, &client, &session).await.state;
    // The gated process still runs: deleting the session would end it.
    let delete_refused = client
        .request::<SessionDelete>(&SessionDeleteParams {
            session: session.clone(),
            unless_attached: false,
            work: DeleteWork::Refuse,
        })
        .await
        .is_err();
    // Checked now: a deleted session never shows the rest.
    assert!(
        delete_refused,
        "a session whose served work runs was deleted; log:\n{}",
        sandbox.isolated.daemon_log()
    );
    // The gated process exits once the gate is written, after the turn.
    std::fs::write(&gate, "go\n").expect("the gated process reads the gate");
    follower
        .read_until(|event| match event {
            SessionEvent::Background { work } => work
                .iter()
                .any(|work| work.title == "cat gate" && work.status == BackgroundStatus::Completed),
            _ => false,
        })
        .await;
    // Its result waits undelivered, and nothing wakes the session for it,
    // so it holds no daemon upgrade: a restart would cut nothing short.
    let restart_cuts_short = restart_cuts_short(&sandbox).await;
    prompt(&client, &session, "Go on.", &environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let second_state = settled_job(&sandbox, &client, &session).await.state;
    let events = follower.leave().await;
    // Discovery and the listing, then the two starts.
    let replies = journaled(&journal, "mcp/message", Part::Reply);
    let (quick, gated) = (started_process(&replies[2]), started_process(&replies[3]));
    let steers = prompt_blocks(&journaled(
        &journal,
        "_session/steering",
        Part::Param("prompt"),
    ));
    let prompts = prompt_blocks(&journaled(
        &journal,
        "session/prompt",
        Part::Param("prompt"),
    ));
    let carries = |text: &str, process: &str| text.contains(&format!("process_id: {process}"));

    assert_eq!(
        (
            (first_state, second_state),
            restart_cuts_short,
            // One steer, carrying the quick task's exit and not the gated
            // one's.
            steers
                .iter()
                .map(|blocks| (
                    blocks.iter().any(|text| carries(text, &quick)),
                    blocks.iter().any(|text| carries(text, &gated)),
                ))
                .collect::<Vec<_>>(),
            // The first prompt is the person's text alone; the second
            // carries the gated task's exit alone, as a block of its own
            // ahead of the person's text.
            prompts
                .iter()
                .map(|blocks| (
                    blocks.len(),
                    blocks.iter().any(|text| carries(text, &quick)),
                    blocks.first().is_some_and(|text| carries(text, &gated)),
                    blocks.last().map(String::as_str),
                ))
                .collect::<Vec<_>>(),
            cards_titled(&events, "Completed · true"),
            cards_titled(&events, "Completed · cat gate"),
        ),
        (
            (JobState::Completed, JobState::Completed),
            0,
            vec![(true, false)],
            vec![
                (1, false, false, Some("Start the work.")),
                (2, false, true, Some("Go on.")),
            ],
            1,
            1,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// What a daemon restart would cut short now, as the daemon tells a client
/// of a newer protocol at its hello: jobs in progress and work of their own
/// that an upgrade waits for.
async fn restart_cuts_short(sandbox: &Sandbox) -> u64 {
    let newer = ProtocolVersion::new(PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor + 1);
    match crate::skew::hello(sandbox, newer, &BuildId::new("another build")).await {
        Err(VersionMismatch {
            restart: Some(cost),
            ..
        }) => cost.in_progress,
        other => panic!("expected a newer client refused with a restart cost, got {other:?}"),
    }
}

/// The text of each assistant message `session`'s file saved, in order.
fn saved_replies(sandbox: &Sandbox, session: &SessionId) -> Vec<String> {
    saved_messages(sandbox, session, "Assistant")
}

/// The text of each message of `role` (`User`, `Assistant`) `session`'s
/// file saved, in order: the first save is a snapshot, each later one a
/// delta.
pub(super) fn saved_messages(sandbox: &Sandbox, session: &SessionId, role: &str) -> Vec<String> {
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
            let blocks = message.get(role)?.as_array()?;
            Some(
                blocks
                    .iter()
                    .filter_map(|block| block["Text"].as_str())
                    .collect(),
            )
        })
        .collect()
}

// Covers: a served task's exit that the agent declines to take as a steer
// (`promptRequired`) is sent as a follow-up turn as its turn ends, within
// the same daemon turn. The daemon turn answers with the follow-up's reply,
// as a Rho session's turn answers with its last, and the session's file
// keeps both replies, in order. Kills: the follow-up's reply replacing the
// first in the session's history (it saved only the run's answer), and a
// turn answering with the first reply.
// Owner: daemon sessions on an external runtime (follow-up turns' replies).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follow_up_turn_for_background_results_keeps_both_replies() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_tools_follow_up.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;

    prompt(&client, &session, "Start the work.", &environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let state = settled_job(&sandbox, &client, &session).await.state;
    let answers: Vec<TurnOutcome> = follower
        .leave()
        .await
        .into_iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::TurnEnded { outcome, .. } => Some(outcome),
            _ => None,
        })
        .collect();

    assert_eq!(
        (state, answers, saved_replies(&sandbox, &session)),
        (
            JobState::Completed,
            vec![TurnOutcome::Answered {
                text: "rho-claude-follow-up-heard".to_owned(),
                stop: AnswerStop::EndTurn,
            }],
            vec![
                "rho-claude-follow-up-first".to_owned(),
                "rho-claude-follow-up-heard".to_owned(),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// A new session on Claude Code whose client takes the turns the daemon
/// starts (`idle_wake: turn`), as the terminal UI's does.
pub(super) async fn new_woken_claude_session(
    sandbox: &Sandbox,
    client: &Client,
    environment: ClientEnvironment,
) -> SessionId {
    let mut opening = on_claude_code(sandbox, environment, /*parent*/ None);
    opening.params.setup = SessionSetup {
        idle_wake: IdleWake::Turn,
        ..SessionSetup::default()
    };
    client
        .request::<SessionNewQueried>(&opening)
        .await
        .expect("the agent's session opens")
        .session
}

// Covers: a Claude Code session whose client takes the daemon's turns is
// woken for a served task that exits once the session sits idle: the daemon
// starts a turn of its own, with no person's prompt, whose prompt carries
// the task's exit as a block of its own ahead of the turn's own text. Its
// clients see no user message for it, as for a Rho session's delivery turn,
// and the exit's card once; the session's file saves the delivered results
// as the turn's user message, and the agent's reply after it. Once a daemon
// restart reopens the session, an attach replays the conversation clients
// saw live, with no user message for the delivery either. Kills: the
// ACP engine refusing daemon turns (no second prompt, the job's state never
// moves), the session waiting as `HoldPrompt` with wakes asked for (no
// watcher starts the turn), the delivery turn showing its prompt as a
// user's message or the card twice, results never committed (a later wake
// delivers them again), a delivery turn saving no user message (the
// file's history no longer alternates), and the run's journal recording the
// delivery's prompt as the user's (the replay shows a user message live
// clients never saw).
// Owner: daemon sessions on an external runtime (idle wakes).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_claude_session_is_woken_for_a_served_tasks_exit() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_tools_wake.json");
    sandbox.set_permission_mode("bypass");
    // The process blocks reading it until the test writes it.
    let gate = gate(&sandbox);
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_woken_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let journal = fake_claude_journal(&sandbox);

    prompt(&client, &session, "Start the work.", &environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    // The gated process exits once the gate is written, after the turn
    // ended: nothing but the daemon starts the next turn.
    std::fs::write(&gate, "go\n").expect("the gated process reads the gate");
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let state = settled_job(&sandbox, &client, &session).await.state;
    let events = follower.leave().await;
    // Discovery and the listing, then the start.
    let replies = journaled(&journal, "mcp/message", Part::Reply);
    let gated = started_process(&replies[2]);
    let carries = |text: &str| text.contains(&format!("process_id: {gated}"));
    let prompts = prompt_blocks(&journaled(
        &journal,
        "session/prompt",
        Part::Param("prompt"),
    ));
    // Each turn's user messages and how it ended, in order.
    let mut turns: Vec<(usize, Option<TurnOutcome>)> = vec![(0, None)];
    for (_, event) in &events {
        let current = turns.last_mut().expect("a turn");
        match event {
            SessionEvent::UserMessage { .. } => current.0 += 1,
            SessionEvent::TurnEnded { outcome, .. } => {
                current.1 = Some(outcome.clone());
                turns.push((0, None));
            }
            _ => {}
        }
    }
    turns.pop();
    let saved_prompts = saved_messages(&sandbox, &session, "User");
    let shown_rows = vec![
        "person: Start the work.".to_owned(),
        "agent: rho-claude-wake-started".to_owned(),
        "agent: rho-claude-wake-heard".to_owned(),
    ];
    // A restart reopens the session from its file: what the attach replays
    // is what clients saw live.
    let restarted = sandbox
        .rho("tool-call")
        .args(["daemon", "restart"])
        .status()
        .unwrap();
    let live = conversation(&events.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>());
    let replayed = conversation(&replayed(&sandbox, &session).await);

    assert_eq!(
        (
            state,
            turns,
            // The person's text alone, then the delivered exit as a block
            // of its own ahead of the turn's own text.
            prompts
                .iter()
                .map(|blocks| (
                    blocks.len(),
                    blocks.first().is_some_and(|text| carries(text)),
                    blocks.last().is_some_and(|text| carries(text)),
                ))
                .collect::<Vec<_>>(),
            prompts.first().and_then(|blocks| blocks.first()).cloned(),
            cards_titled(&events, "Completed · cat gate"),
            saved_prompts
                .iter()
                .map(|text| (text == "Start the work.", carries(text)))
                .collect::<Vec<_>>(),
            saved_replies(&sandbox, &session),
            restarted.success(),
            (live, replayed),
        ),
        (
            JobState::Completed,
            vec![
                (
                    1,
                    Some(TurnOutcome::Answered {
                        text: "rho-claude-wake-started".to_owned(),
                        stop: AnswerStop::EndTurn,
                    })
                ),
                (
                    0,
                    Some(TurnOutcome::Answered {
                        text: "rho-claude-wake-heard".to_owned(),
                        stop: AnswerStop::EndTurn,
                    })
                ),
            ],
            vec![(1, false, false), (2, true, false)],
            Some("Start the work.".to_owned()),
            1,
            vec![(true, false), (false, true)],
            vec![
                "rho-claude-wake-started".to_owned(),
                "rho-claude-wake-heard".to_owned(),
            ],
            true,
            (shown_rows.clone(), shown_rows),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a delivery turn whose run never sent its prompt, here because the
// agent refused to resume the session, saves nothing to the session's file
// and keeps the results, which then ride ahead of the person's next prompt
// and are saved with neither. Kills: a delivery turn saving its user
// message before its run sent it (the file holds the results as a message
// the agent never got).
// Owner: daemon sessions on an external runtime (idle wakes).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delivery_turn_the_agent_never_got_saves_nothing() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_tools_wake_refused.json");
    sandbox.set_permission_mode("bypass");
    let gate = gate(&sandbox);
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_woken_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let journal = fake_claude_journal(&sandbox);

    prompt(&client, &session, "Start the work.", &environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    std::fs::write(&gate, "go\n").expect("the gated process reads the gate");
    // The delivery turn, which fails as the agent refuses to resume.
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let woken = settled_job(&sandbox, &client, &session).await.state;
    prompt(&client, &session, "Go on.", &environment).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let last = settled_job(&sandbox, &client, &session).await.state;
    follower.leave().await;
    let replies = journaled(&journal, "mcp/message", Part::Reply);
    let gated = started_process(&replies[2]);
    let carries = |text: &str| text.contains(&format!("process_id: {gated}"));
    let prompts = prompt_blocks(&journaled(
        &journal,
        "session/prompt",
        Part::Param("prompt"),
    ));

    assert_eq!(
        (
            (woken, last),
            prompts
                .iter()
                .map(|blocks| (
                    blocks.len(),
                    blocks.first().is_some_and(|text| carries(text)),
                    blocks.last().cloned(),
                ))
                .collect::<Vec<_>>(),
            saved_messages(&sandbox, &session, "User"),
        ),
        (
            (JobState::Failed, JobState::Completed),
            vec![
                (1, false, Some("Start the work.".to_owned())),
                (2, true, Some("Go on.".to_owned())),
            ],
            vec!["Start the work.".to_owned(), "Go on.".to_owned()],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// What a fresh client attaching to `session` replays of it.
async fn replayed(sandbox: &Sandbox, session: &SessionId) -> Vec<SessionEvent> {
    let (mut follower, attached) = Follower::attach(sandbox, session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    follower
        .leave()
        .await
        .into_iter()
        .map(|(_, event)| event)
        .collect()
}

/// Where a daemon restart cuts a person's turn on Claude Code short.
#[derive(Clone, Copy, Debug)]
enum CutShort {
    /// Before the turn's run sent the person's prompt: the agent's process
    /// stalls on `session/resume`.
    BeforeThePrompt,
    /// Once the agent took the prompt: its turn hangs on it.
    AfterThePrompt,
}

// Covers: `rho daemon restart` during a person's turn on Claude Code, in a
// session whose client takes the daemon's turns, continues that turn once
// the client attaches again. Cut short before the turn's run sent the
// person's prompt, the continuing turn sends the agent that prompt, which
// the session's file saved and clients show once; cut short after, it
// sends the restart's note, which the file saves once sent and clients
// never see as a person's message. Kills: the continuing turn always
// sending the restart's note (the agent never hears the person's prompt),
// the run not noting its prompt unsent before its process starts (same),
// the run not clearing that note as it sends the prompt (the second case
// resends the person's prompt), a resent prompt saved or shown again, and
// the restart's note recorded as a person's message.
// Owner: daemon sessions on an external runtime (restart continuation).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_continues_a_claude_turn_with_the_prompt_the_agent_never_got() {
    for cut in [CutShort::BeforeThePrompt, CutShort::AfterThePrompt] {
        // The fixture, the file its agent makes once it holds the turn, and
        // what follows the person's two prompts among the agent's prompts
        // and the file's user messages: the restart's note once it is sent.
        let (fixture, held, note) = match cut {
            CutShort::BeforeThePrompt => ("session_restart_unsent.json", "resume-stalled", vec![]),
            CutShort::AfterThePrompt => ("session_restart_sent.json", "prompt-held", vec![None]),
        };
        let sandbox = Sandbox::new();
        let environment = fake_claude_playing(&sandbox, fixture);
        sandbox.set_permission_mode("bypass");
        let client = sandbox.start_daemon("tool-call").await;
        let session = new_woken_claude_session(&sandbox, &client, environment.clone()).await;
        let journal = fake_claude_journal(&sandbox);

        prompt(&client, &session, "Remember ZEBRA.", &environment).await;
        let first = settled_job(&sandbox, &client, &session).await.state;
        prompt(&client, &session, "What was it?", &environment).await;
        // Within the agent's setup budget, before the run gives up on a
        // stalled `session/resume`.
        sandbox
            .poll_until("the agent to hold the turn", async || {
                sandbox.workspace.join(held).exists().then_some(())
            })
            .await;
        let restarted = sandbox
            .rho("tool-call")
            .args(["daemon", "restart"])
            .status()
            .unwrap();
        // As the terminal UI reattaches, taking the daemon's turns.
        let client = sandbox.connect().await;
        let reattached = client
            .request::<SessionAttach>(&SessionAttachParams {
                session: session.clone(),
                after: None,
                environment: environment.clone(),
                setup: SessionSetup {
                    idle_wake: IdleWake::Turn,
                    ..SessionSetup::default()
                },
            })
            .await
            .unwrap();
        let continued = settled_job(&sandbox, &client, &session).await.state;
        let shown = conversation(&replayed(&sandbox, &session).await);
        let person = |text: &String| {
            ["Remember ZEBRA.", "What was it?"]
                .contains(&text.as_str())
                .then(|| text.clone())
        };
        // The person's text each prompt ends with; `None` for another.
        let prompts: Vec<Option<String>> = prompt_blocks(&journaled(
            &journal,
            "session/prompt",
            Part::Param("prompt"),
        ))
        .iter()
        .map(|blocks| blocks.last().and_then(person))
        .collect();
        let saved_prompts: Vec<Option<String>> = saved_messages(&sandbox, &session, "User")
            .iter()
            .map(person)
            .collect();
        let persons = [
            Some("Remember ZEBRA.".to_owned()),
            Some("What was it?".to_owned()),
        ];
        let asked: Vec<Option<String>> = persons.into_iter().chain(note).collect();

        assert_eq!(
            (
                (first, restarted.success(), reattached.state, continued),
                prompts,
                saved_prompts,
                saved_replies(&sandbox, &session),
                shown,
            ),
            (
                (
                    JobState::Completed,
                    true,
                    JobState::Running,
                    JobState::Completed
                ),
                asked.clone(),
                asked,
                vec![
                    "rho-claude-restart-first".to_owned(),
                    "rho-claude-restart-resumed".to_owned(),
                ],
                vec![
                    "person: Remember ZEBRA.".to_owned(),
                    "agent: rho-claude-restart-first".to_owned(),
                    "person: What was it?".to_owned(),
                    "agent: rho-claude-restart-resumed".to_owned(),
                ],
            ),
            "{cut:?}, log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}
