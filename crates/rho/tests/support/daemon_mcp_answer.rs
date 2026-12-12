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
        Ok("pre-exec") => launch_daemon(),
        Ok("off-question") => "off-question",
        Ok("off-read") => "off-read",
        Ok("matrix-question") => "matrix-question",
        Ok("matrix-read") => "matrix-read",
        Ok("client-matrix") => "client-matrix",
        _ => {
            // Run each arm once, in its own libtest process. Its ordinary output
            // must not be published by nextest's fixture-only success reporting.
            let mut passed = true;
            for arm in [
                "off-question",
                "matrix-question",
                "off-read",
                "matrix-read",
                "client-matrix",
            ] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "mcp::answer::an_mcp_host_answers_a_persons_sessions_question",
                        "--nocapture",
                    ])
                    .env("RHO_MCP_DIAGNOSTIC_CASE", arm)
                    .output()
                    .expect("launch diagnostic arm");
                if arm.starts_with("off-") {
                    let captured = String::from_utf8_lossy(&output.stderr);
                    let panic_frames =
                        captured.contains("stack backtrace:") && captured.contains("launch_daemon");
                    eprintln!("paired {arm} panic_frames={panic_frames}");
                }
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
    #[cfg(target_os = "macos")]
    let _title_evidence;
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    #[cfg(not(target_os = "macos"))]
    let person = sandbox.start_daemon("tool-call").await;
    #[cfg(target_os = "macos")]
    let person = {
        let client = sandbox.rho("tool-call");
        let client_clean = !client
            .get_envs()
            .any(|(name, _)| name == "RUST_LIB_BACKTRACE");
        eprintln!("MCP_DIAG client_command_unmodified={client_clean}");
        let person = if case == "client-matrix" {
            let mut client = client;
            let status = client
                .env("RHO_TUI_TEST_MODE", "matrix")
                .args(["daemon", "start"])
                .status()
                .unwrap();
            assert!(status.success());
            sandbox.connect().await
        } else if case.starts_with("matrix-") {
            sandbox.start_titling_daemon("tool-call").await
        } else {
            // This child execs rho in place with the same two backtrace settings.
            let mut launcher = sandbox.rho_at(&std::env::current_exe().unwrap(), "tool-call");
            launcher
                .args([
                    "--exact",
                    "mcp::answer::an_mcp_host_answers_a_persons_sessions_question",
                    "--nocapture",
                ])
                .env("RHO_MCP_DIAGNOSTIC_CASE", "pre-exec")
                .env("RUST_LIB_BACKTRACE", "0")
                .stderr(std::process::Stdio::inherit());
            let (daemon, person) = sandbox.spawn_daemon(launcher, &[]).await;
            let same_child = sandbox.isolated.daemon_pid() == Some(daemon.id());
            eprintln!("MCP_DIAG exec_identity={same_child}");
            person
        };
        _title_evidence = TitleEvidence(
            std::fs::File::open(sandbox.isolated.rho_home().join("logs/daemon.log")).unwrap(),
        );
        person
    };
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let session = sandbox.new_session(&person).await;
    #[cfg(target_os = "macos")]
    if case.ends_with("-read") {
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
        title_snapshot(&sandbox, &session).await;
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
    {
        title_snapshot(&sandbox, &session).await;
        eprintln!("MCP_DIAG completed-turn");
    }
}

#[cfg(target_os = "macos")]
fn launch_daemon() -> ! {
    use std::{
        backtrace::{Backtrace, BacktraceStatus},
        os::unix::process::CommandExt,
    };
    let lib_off = std::env::var("RUST_LIB_BACKTRACE").as_deref() == Ok("0");
    let panic_on = std::env::var("RUST_BACKTRACE").as_deref() == Ok("1");
    let disabled = Backtrace::capture().status() == BacktraceStatus::Disabled;
    eprintln!("MCP_DIAG launch lib_off={lib_off} panic_on={panic_on} capture_disabled={disabled}");
    // Default panic hook output stays inside the supervisor's captured pipe.
    let _ = std::panic::catch_unwind(|| panic!("isolated panic diagnostic"));
    let _ = std::process::Command::new(env!("CARGO_BIN_EXE_rho"))
        .args(["daemon", "run"])
        .env_remove("RHO_MCP_DIAGNOSTIC_CASE")
        .stderr(std::process::Stdio::null())
        .exec();
    panic!("could not exec fixture daemon")
}

#[cfg(target_os = "macos")]
async fn title_snapshot(sandbox: &Sandbox, session: &rho_protocol::SessionId) {
    let (_, attached) = Follower::attach(sandbox, session, Vec::new(), None).await;
    let generated = attached.title.as_deref() == Some("Fixture session title");
    eprintln!("MCP_DIAG title_fixture_visible={generated}");
}

#[cfg(target_os = "macos")]
struct TitleEvidence(std::fs::File);

#[cfg(target_os = "macos")]
impl Drop for TitleEvidence {
    fn drop(&mut self) {
        use std::io::Read;
        let mut log = String::new();
        let missing =
            rho_providers::model::registry::missing_credentials_error("xai-oauth").to_string();
        let category = if self.0.read_to_string(&mut log).is_err() {
            "unavailable"
        } else if let Some(warning) = log
            .lines()
            .find(|line| line.contains("could not title session"))
        {
            if warning.contains(&missing) {
                "missing-credentials"
            } else {
                "other"
            }
        } else {
            "no-title-warning"
        };
        eprintln!("MCP_DIAG title_category={category}");
    }
}
