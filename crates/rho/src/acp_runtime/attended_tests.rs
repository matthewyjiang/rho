//! A run a person attends: the driver puts what its policy leaves to a
//! person to them, answers the agent as they do, and advertises forms; a
//! run nobody attends fails those asks closed.

use super::{
    permission::{Asking, PermissionDecision},
    person::{Heard, Person, PersonAnswer, PersonAsk},
    policy::AcpProtocol,
    scripted_agent::{Record, Script, ScriptedAgent, Step, V2Script, V2Step},
    session::run_on_channel,
    test_support::*,
    AcpSessionRequest,
};
use crate::{permission::PermissionMode, run_artifacts::AttachmentEvent, subagent::RunState};
use agent_client_protocol::{
    v1::schema::{
        ContentChunk, CurrentModeUpdate, PermissionOption, PermissionOptionKind, SessionUpdate,
        StopReason, ToolCall, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
    },
    v2::schema as v2,
    Channel,
};
use pretty_assertions::assert_eq;
use rho_sdk::{HostInputResponse, HostInputSource};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

/// What the person heard, in order: each ask's kind and what it shows, and
/// the mode the agent left plan mode for.
type Noted = Arc<Mutex<Vec<(String, String)>>>;

/// A person who approves every plan and tool call and picks `Blue` for
/// each form's `question_0`, noting what they heard.
fn approving_person() -> (Person, Noted) {
    let (person, mut heard) = Person::channel();
    let noted = Noted::default();
    let noting = Arc::clone(&noted);
    tokio::spawn(async move {
        while let Some(heard) = heard.recv().await {
            let asked = match heard {
                Heard::Asked(asked) => asked,
                Heard::LeftPlan(mode) => {
                    let left = ("left".to_owned(), mode.as_str().to_owned());
                    noting.lock().unwrap().push(left);
                    continue;
                }
            };
            let (note, answer) = match asked.ask {
                PersonAsk::Tool { asked, .. } => (
                    ("tool", asked.title.unwrap_or_default()),
                    PersonAnswer::Allow,
                ),
                PersonAsk::PlanExit { plan, to, .. } => (
                    ("plan", format!("{plan} -> {}", to.as_str())),
                    PersonAnswer::Allow,
                ),
                PersonAsk::Form { request, .. } => {
                    let questions = request
                        .questions()
                        .iter()
                        .map(|question| question.id().to_owned())
                        .collect::<Vec<_>>()
                        .join(",");
                    let answers = HostInputResponse::new()
                        .with_source(HostInputSource::User)
                        .answer("question_0", vec!["Blue".to_owned()]);
                    (("form", questions), PersonAnswer::Form(Ok(answers)))
                }
            };
            noting
                .lock()
                .unwrap()
                .push((note.0.to_owned(), note.1.to_owned()));
            let _ = asked.reply.send(answer);
        }
    });
    (person, noted)
}

/// What the agent heard: its requests and its replies to Rho's answers.
struct AgentHeard {
    requests: Vec<Value>,
    replies: Vec<Value>,
}

async fn exercise(request: AcpSessionRequest, policy: TestPolicy, script: Script) -> AgentHeard {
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
    let record: std::sync::MutexGuard<'_, Record> = record.lock().unwrap();
    AgentHeard {
        requests: record.requests.clone(),
        replies: record.replies.clone(),
    }
}

/// Claude's `ExitPlanMode` ask: approving it (`allow_once`) moves Claude
/// to `default`.
fn plan_exit() -> Vec<Step> {
    plan_exit_offering(vec![
        PermissionOption::new(
            "exit-plan-default",
            "Yes, manually approve edits",
            PermissionOptionKind::AllowOnce,
        ),
        PermissionOption::new("plan-no", "No", PermissionOptionKind::RejectOnce),
    ])
}

fn plan_exit_offering(options: Vec<PermissionOption>) -> Vec<Step> {
    vec![
        Step::Update {
            update: Box::new(SessionUpdate::ToolCall(
                ToolCall::new("plan-1", "Approve Plan").kind(ToolKind::SwitchMode),
            )),
        },
        Step::Permission {
            call: Box::new(ToolCallUpdate::new(
                "plan-1",
                ToolCallUpdateFields::new()
                    .kind(ToolKind::SwitchMode)
                    .raw_input(json!({"plan": "ship it"})),
            )),
            options,
        },
    ]
}

/// Claude's `AskUserQuestion` form, shaped as claude-agent-acp 0.114.0
/// sends it: one titled single select and its free-text companion.
fn ask_user_question() -> Step {
    Step::Extension {
        method: "elicitation/create".into(),
        params: json!({
            "mode": "form",
            "sessionId": "scripted-session",
            "toolCallId": "ask-1",
            "message": "Which color?",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "question_0": {
                        "type": "string",
                        "title": "Color",
                        "oneOf": [
                            {"const": "Red", "title": "Red"},
                            {"const": "Blue", "title": "Blue"}
                        ]
                    },
                    "question_0_custom": {
                        "type": "string",
                        "title": "Other",
                        "description": "Type your own answer (optional)."
                    }
                }
            }
        }),
    }
}

fn end(text: &str) -> Vec<Step> {
    vec![
        Step::Update {
            update: Box::new(SessionUpdate::AgentMessageChunk(ContentChunk::new(
                text.to_owned().into(),
            ))),
        },
        Step::Stop {
            reason: StopReason::EndTurn,
        },
    ]
}

/// The client capabilities `initialize` advertised.
fn capabilities(record: &AgentHeard) -> Value {
    record
        .requests
        .iter()
        .find(|request| request["method"] == "initialize")
        .map(|request| request["params"]["clientCapabilities"]["elicitation"].clone())
        .unwrap_or_default()
}

// Covers: in a run a person attends, `initialize` advertises forms; a plan
// exit the policy leaves to the person reaches them with its plan and the
// mode it leads to, and their approval selects the agent's `allow_once`,
// moves the policy to the mode the agent then switches to, so the switch
// keeps the run, and tells the person the agent left; a form reaches them
// as questions, and their answer goes back as the form's content.
// Owner: ACP driver (asks put to a person).
#[tokio::test]
async fn an_attended_run_puts_plan_exits_and_forms_to_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let (person, heard) = approving_person();
    let mut request = request(dir.path(), None);
    request.overrides.person = Some(person);
    let mut policy = TestPolicy::new(dir.path());
    policy.decision = PermissionDecision::AskPerson(Asking::PlanExit {
        to: PermissionMode::Supervised,
    });
    policy.mode = Some("plan".into());
    policy.plan_exit_to = Some("default".into());
    let mut turn = plan_exit();
    turn.push(Step::Update {
        update: Box::new(SessionUpdate::CurrentModeUpdate(CurrentModeUpdate::new(
            "default",
        ))),
    });
    turn.push(ask_user_question());
    turn.extend(end("done"));
    let script = Script {
        modes: vec!["plan".into(), "default".into()],
        turns: vec![turn],
        ..Script::default()
    };

    let record = exercise(request, policy, script).await;
    let (status, _) = read_artifacts(dir.path());

    assert_eq!(
        (
            status.state,
            capabilities(&record),
            heard.lock().unwrap().clone(),
            record.replies,
        ),
        (
            RunState::Ok,
            json!({"form": {}}),
            vec![
                ("plan".to_owned(), "ship it -> supervised".to_owned()),
                ("left".to_owned(), "supervised".to_owned()),
                ("form".to_owned(), "question_0,question_0_custom".to_owned()),
            ],
            vec![
                json!({"method": "session/request_permission", "result": {
                    "outcome": {"outcome": "selected", "optionId": "exit-plan-default"}
                }}),
                json!({"method": "elicitation/create", "result": {
                    "action": "accept", "content": {"question_0": "Blue"}
                }}),
            ],
        )
    );
}

// Covers: in a run nobody attends, `initialize` advertises no forms, an
// ask the policy leaves to a person is rejected, and a form the agent
// sends anyway is cancelled rather than left waiting.
// Owner: ACP driver (asks put to a person).
#[tokio::test]
async fn an_unattended_run_fails_a_persons_asks_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = TestPolicy::new(dir.path());
    policy.decision = PermissionDecision::AskPerson(Asking::Tool);
    let mut turn = plan_exit();
    turn.push(ask_user_question());
    turn.extend(end("done"));

    let record = exercise(request(dir.path(), None), policy, script_of(turn)).await;

    assert_eq!(
        (capabilities(&record), record.replies),
        (
            Value::Null,
            vec![
                json!({"method": "session/request_permission", "result": {
                    "outcome": {"outcome": "selected", "optionId": "plan-no"}
                }}),
                json!({"method": "elicitation/create", "result": {"action": "cancel"}}),
            ],
        )
    );
}

// Covers: a plan the person approves that the agent offers no `allow_once`
// for is rejected, and the person is not told the agent left plan mode.
// Owner: ACP driver (asks put to a person).
#[tokio::test]
async fn an_approved_plan_the_agent_cannot_take_keeps_the_run_in_plan() {
    let dir = tempfile::tempdir().unwrap();
    let (person, heard) = approving_person();
    let mut request = request(dir.path(), None);
    request.overrides.person = Some(person);
    let mut policy = TestPolicy::new(dir.path());
    policy.decision = PermissionDecision::AskPerson(Asking::PlanExit {
        to: PermissionMode::Supervised,
    });
    policy.mode = Some("plan".into());
    policy.plan_exit_to = Some("default".into());
    let mut turn = plan_exit_offering(vec![PermissionOption::new(
        "plan-no",
        "No",
        PermissionOptionKind::RejectOnce,
    )]);
    turn.extend(end("done"));
    let script = Script {
        modes: vec!["plan".into(), "default".into()],
        turns: vec![turn],
        ..Script::default()
    };

    let record = exercise(request, policy, script).await;

    assert_eq!(
        (heard.lock().unwrap().clone(), record.replies),
        (
            vec![("plan".to_owned(), "ship it -> supervised".to_owned())],
            vec![json!({"method": "session/request_permission", "result": {
                "outcome": {"outcome": "selected", "optionId": "plan-no"}
            }})],
        )
    );
}

fn script_of(turn: Vec<Step>) -> Script {
    Script {
        turns: vec![turn],
        ..Script::default()
    }
}

/// The form a v2 agent asks: which color, Red or Blue.
fn v2_color_form() -> V2Step {
    let form = json!({
        "mode": "form",
        "sessionId": "scripted-session",
        "toolCallId": "toolu_2",
        "message": "Which color?",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "question_0": {
                    "type": "string",
                    "title": "Color",
                    "oneOf": [{"const": "Red", "title": "Red"}, {"const": "Blue", "title": "Blue"}]
                },
                "question_0_custom": {"type": "string", "title": "Other"}
            }
        }
    });
    V2Step::Form {
        request: Box::new(serde_json::from_value(form).unwrap()),
    }
}

/// A v2 turn in which the agent asks to run its Write, as claude-agent-acp
/// 0.114.0 does in default mode, then asks a form.
fn v2_asking_script() -> Script {
    let write = v2::ToolCallUpdate::new("toolu_1")
        .name("Write".to_owned())
        .title("Write a.txt".to_owned())
        .kind(v2::ToolKind::Edit);
    Script {
        v2: Some(V2Script {
            turns: vec![vec![
                V2Step::Running,
                V2Step::Update {
                    session: None,
                    update: Box::new(v2::SessionUpdate::ToolCallUpdate(write.clone())),
                },
                V2Step::Permission {
                    title: "Write a.txt".into(),
                    call: Some(Box::new(write)),
                },
                v2_color_form(),
                V2Step::Idle { stop_reason: None },
            ]],
            ..V2Script::default()
        }),
        ..Script::default()
    }
}

// Covers: on ACP v2 as on v1, a run a person attends advertises forms and
// puts the agent's tool ask and form to the person, answering as they do;
// a run nobody attends advertises none, rejects what its policy leaves to
// a person, and cancels a form the agent sends anyway.
// Owner: ACP v2 client (asks put to a person).
#[tokio::test]
async fn a_v2_run_puts_asks_to_the_person_who_attends_it() {
    let allowed = json!({"method": "session/request_permission", "result": {
        "outcome": {"outcome": "selected", "optionId": "allow"}
    }});
    let rejected = json!({"method": "session/request_permission", "result": {
        "outcome": {"outcome": "selected", "optionId": "reject"}
    }});
    let cases = [
        (
            true,
            json!({"form": {}}),
            vec![
                ("tool".to_owned(), "Write a.txt".to_owned()),
                ("form".to_owned(), "question_0,question_0_custom".to_owned()),
            ],
            vec![
                allowed,
                json!({"method": "elicitation/create", "result": {
                    "action": "accept", "content": {"question_0": "Blue"}
                }}),
            ],
        ),
        (
            false,
            Value::Null,
            vec![],
            vec![
                rejected,
                json!({"method": "elicitation/create", "result": {"action": "cancel"}}),
            ],
        ),
    ];
    for (attended, forms, expected_heard, replies) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (person, heard) = approving_person();
        let mut request = request(dir.path(), None);
        request.overrides.person = attended.then_some(person);
        let mut policy = TestPolicy::new(dir.path());
        policy.protocol = AcpProtocol::V2;
        policy.decision = PermissionDecision::AskPerson(Asking::Tool);

        let record = exercise(request, policy, v2_asking_script()).await;
        let (status, _) = read_artifacts(dir.path());
        let advertised = record
            .requests
            .iter()
            .find(|request| request["method"] == "initialize")
            .map(|request| request["params"]["capabilities"]["elicitation"].clone())
            .unwrap_or_default();

        assert_eq!(
            (
                status.state,
                advertised,
                heard.lock().unwrap().clone(),
                record.replies
            ),
            (RunState::Ok, forms, expected_heard, replies),
            "attended: {attended}"
        );
    }
}

// Covers: an ask the agent stops waiting on (`$/cancel_request`), as when
// it aborts the tool call, is withdrawn from the person while the run goes
// on and ends well, rather than stay open for an answer nobody reads.
// Owner: ACP v2 client (asks put to a person).
#[tokio::test]
async fn an_ask_the_agent_withdraws_is_withdrawn_from_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let (person, mut heard) = Person::channel();
    let mut request = request(dir.path(), None);
    request.overrides.person = Some(person);
    let mut policy = TestPolicy::new(dir.path());
    policy.protocol = AcpProtocol::V2;
    policy.decision = PermissionDecision::AskPerson(Asking::Tool);
    let write = v2::ToolCallUpdate::new("toolu_1")
        .name("Write".to_owned())
        .kind(v2::ToolKind::Edit);
    let script = Script {
        v2: Some(V2Script {
            turns: vec![vec![
                V2Step::Running,
                V2Step::WithdrawnPermission {
                    title: "Write a.txt".into(),
                    call: Some(Box::new(write)),
                },
                V2Step::Idle { stop_reason: None },
            ]],
            ..V2Script::default()
        }),
        ..Script::default()
    };

    // Never answers: only the withdrawal ends the wait.
    let withdrawn = tokio::spawn(async move {
        match heard.recv().await {
            Some(Heard::Asked(mut asked)) => {
                asked.reply.closed().await;
                matches!(asked.ask, PersonAsk::Tool { .. })
            }
            _ => false,
        }
    });
    exercise(request, policy, script).await;
    let (status, _) = read_artifacts(dir.path());

    assert_eq!(
        (withdrawn.await.unwrap(), status.state),
        (true, RunState::Ok)
    );
}

/// A v2 agent message `text`, with `_meta` `meta` when set.
fn v2_message(text: &str, meta: Option<Value>) -> V2Step {
    let chunk = v2::ContentChunk::new(text.to_owned().into(), "message")
        .meta(meta.map(|meta| serde_json::from_value::<v2::Meta>(meta).unwrap()));
    V2Step::Update {
        session: None,
        update: Box::new(v2::SessionUpdate::AgentMessageChunk(chunk)),
    }
}

/// The root session's `idle`, after which the agent's play goes on.
fn v2_idle_state() -> V2Step {
    V2Step::Update {
        session: None,
        update: Box::new(v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(
            v2::IdleStateUpdate::new().stop_reason(v2::StopReason::EndTurn),
        ))),
    }
}

// Covers: an agent that sends its question's form only after the turn
// that asks it went idle, as Devin does, has it put to the person who
// attends the run, and the turn the answer starts is the run's answer; a
// run nobody attends cancels the form and, when no turn follows within the
// after-turn question budget, ends on the question.
// Owner: ACP v2 run boundary (questions after the turn).
#[tokio::test(start_paused = true)]
async fn a_v2_question_after_the_turn_reaches_the_person() {
    let after_answer = |answered: bool| {
        if answered {
            vec![
                V2Step::Running,
                v2_message("Blue it is", None),
                V2Step::Idle { stop_reason: None },
            ]
        } else {
            vec![V2Step::Done]
        }
    };
    // (attended, expected (answer, heard, replies, notices))
    let cases = [
        (
            true,
            (
                Some("Blue it is".to_owned()),
                vec![("form".to_owned(), "question_0,question_0_custom".to_owned())],
                vec![json!({"method": "elicitation/create", "result": {
                    "action": "accept", "content": {"question_0": "Blue"}
                }})],
                vec![],
            ),
        ),
        (
            false,
            (
                Some("Which color?".to_owned()),
                vec![],
                vec![json!({"method": "elicitation/create", "result": {"action": "cancel"}})],
                vec![AttachmentEvent::Notice(
                    "acp: the agent ended its turn on a question, and no turn followed within the after-turn question budget 10 s".into(),
                )],
            ),
        ),
    ];
    for (attended, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (person, heard) = approving_person();
        let mut request = request(dir.path(), None);
        request.overrides.person = attended.then_some(person);
        let mut policy = TestPolicy::new(dir.path());
        policy.protocol = AcpProtocol::V2;
        policy.question_meta = Some("question");
        let turn = [
            vec![
                V2Step::Running,
                v2_message("Which color?", Some(json!({"question": true}))),
                v2_idle_state(),
                v2_color_form(),
            ],
            after_answer(attended),
        ]
        .concat();
        let script = Script {
            v2: Some(V2Script {
                turns: vec![turn],
                ..V2Script::default()
            }),
            ..Script::default()
        };

        // timing-ok: the unattended row's 10 s wait runs out on tokio's
        // paused clock (start_paused); nothing waits in real time
        let record = exercise(request, policy, script).await;
        let (status, events) = read_artifacts(dir.path());
        let notices = events
            .into_iter()
            .filter(|event| matches!(event, AttachmentEvent::Notice(_)))
            .collect::<Vec<_>>();

        assert_eq!(
            (
                status.state,
                (
                    status.result,
                    heard.lock().unwrap().clone(),
                    record.replies,
                    notices
                )
            ),
            (RunState::Ok, expected),
            "attended: {attended}"
        );
    }
}
