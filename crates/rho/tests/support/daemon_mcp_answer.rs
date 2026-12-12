//! An MCP host answers a session's question through `rho mcp serve`'s
//! `answer`, as an agent outside any session: the session a person opened
//! included, as an orchestrating agent relays the user's pick.

use pretty_assertions::assert_eq;
use rho_protocol::{Resolution, SessionEvent};
use serde_json::{json, Value};

use super::{call, stdio_server, stopped, Sandbox};
use crate::sessions::Follower;

// Covers: a person's session waits on a questionnaire; an MCP host finds the
// request id and questions in `wait`'s `inputs`, has an answer naming no
// choice of a question that takes no text refused with the question left
// open, answers a yes/no question by its label `Yes` (value `yes`) and a
// question that takes text by a choice, and the asking tool gets the
// answers with source `agent`; every attached client sees the question
// closed by an agent; a second answer finds the question closed.
// Owner: rho mcp serve `answer`, daemon
// `rho/session/answer_question_by_agent`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_mcp_host_answers_a_persons_sessions_question() {
    #[cfg(target_os = "macos")]
    let case = match std::env::var("RHO_MCP_DIAGNOSTIC_CASE").as_deref() {
        Ok("question") => "question",
        Ok("read") => "read",
        _ => {
            // Run each arm once, in its own libtest process. Its ordinary output
            // must not be published by nextest's fixture-only success reporting.
            let mut passed = true;
            for arm in ["question", "read"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "mcp::answer::an_mcp_host_answers_a_persons_sessions_question",
                        "--nocapture",
                    ])
                    .env("RHO_MCP_DIAGNOSTIC_CASE", arm)
                    .output()
                    .expect("launch diagnostic arm");
                let mut exercised = false;
                for line in String::from_utf8_lossy(&output.stderr).lines() {
                    if line == "MCP_DIAG completed-turn" {
                        exercised = true;
                    }
                    if let Some(summary) = line.strip_prefix("MCP_DIAG ") {
                        if summary
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || " _.$:=-+(),[]{}µ".contains(c))
                        {
                            eprintln!("paired {arm} {summary}");
                        }
                    }
                }
                eprintln!(
                    "paired {arm} passed={} completed_turn={exercised}",
                    output.status.success()
                );
                passed &= output.status.success() && exercised;
            }
            assert!(passed, "a matched diagnostic arm failed");
            return;
        }
    };
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let person = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let session = sandbox.new_session(&person).await;
    #[cfg(target_os = "macos")]
    if case == "read" {
        let marker = "diagnostic-fixture-content";
        std::fs::write(sandbox.workspace.join("fixture.txt"), marker).unwrap();
        let read = json!({"id":"read", "name":"read_file", "arguments":{"path":"fixture.txt"}});
        sandbox.prompt_tool_call(&person, &session, &read).await;
        let (_watcher, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
        let ended = stopped(&host, &session).await;
        assert_eq!(ended["state"], json!("completed"));
        assert!(ended["outcome"]["text"]
            .as_str()
            .is_some_and(|text| text.contains(marker)));
        eprintln!("MCP_DIAG completed-turn");
        return;
    }
    let question = json!({
        "id": "ask",
        "name": "questionnaire",
        "arguments": {
            "questions": [
                {
                    "id": "height",
                    "question": "Work surface: one row height",
                    "choices": ["Compact", "Comfortable"],
                    "allow_other": true,
                },
                {"id": "ship", "question": "Ship it?", "type": "confirm"},
            ],
        },
    });
    sandbox.prompt_tool_call(&person, &session, &question).await;

    let asked = stopped(&host, &session).await;
    let request = asked["inputs"][0]["id"].clone();
    let (mut watcher, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let answer = |answers: Value| {
        call(
            &host,
            "answer",
            json!({"session": session, "request": request, "answers": answers}),
        )
    };
    let unfit = answer(json!({"height": ["Comfortable"], "ship": ["Tomorrow"]})).await;
    let answered = answer(json!({"height": ["Comfortable"], "ship": ["Yes"]})).await;
    watcher
        .read_until(|event| matches!(event, SessionEvent::InputResolved { .. }))
        .await;
    let again = answer(json!({"height": ["Compact"], "ship": ["No"]})).await;
    let ended = stopped(&host, &session).await;
    let result: Value = serde_json::from_str(ended["outcome"]["text"].as_str().unwrap()).unwrap();

    assert_eq!(
        (
            asked["state"].clone(),
            asked["inputs"][0]["ask"]["questions"][0]["allow_other"].clone(),
            unfit.is_err(),
            answered.map(|answered| answered["session"].clone()),
            watcher.events.last().map(|(_, event)| event.clone()),
            again.is_err(),
            result,
        ),
        (
            json!("waiting_for_input"),
            json!(true),
            true,
            Ok(json!(session)),
            Some(SessionEvent::InputResolved {
                id: serde_json::from_value(request).unwrap(),
                resolution: Resolution::AnsweredByAgent,
            }),
            true,
            json!({
                "answers": [
                    {"id": "height", "answer": "Comfortable"},
                    {"id": "ship", "answer": "yes"},
                ],
                "source": "agent",
            }),
        ),
    );
    #[cfg(target_os = "macos")]
    eprintln!("MCP_DIAG completed-turn");
}
