//! The tools of rho's a daemon session on Claude Code serves its agent over
//! the ACP connection, whose calls run as the session's own: in its mode,
//! and what they ask reaches the person as the session's input requests.

use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use rho_protocol::{
    ApprovalSource, Ask, InputAnswer, JobState, Operation, PermissionMode, ToolCallId,
};

use super::{
    answer, fake_claude_journal, fake_claude_playing, journaled, new_claude_session, next_input,
    prompt, settled_job, Follower, Part, Sandbox,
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
