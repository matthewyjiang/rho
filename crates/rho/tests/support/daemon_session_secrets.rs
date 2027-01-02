//! A secret a person gives a daemon session through the agent's
//! `request_secret` tool, through the real binary: what the session's
//! commands get, what the agent sees, and what the daemon writes.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, SessionAnswer},
    Ask, Client, InputAnswer, JobListParams, JobState, SecretAsks, SecretValue,
    SessionAnswerParams, SessionId, SessionSecretAsk, SessionSetup,
};
use serde_json::{json, Value};

use super::sessions::{files_holding, settled_job, Sandbox};

const VALUE: &str = "tok-given-5b1d";

/// One turn's `codemode` call: asks for `K`, then starts a background
/// process that echoes it, whose notification the session delivers later,
/// and runs a command that echoes it, and one that prints it reversed,
/// which the mask cannot recognize, so the reply shows whether the command
/// got the exact value.
fn ask_then_use() -> Value {
    let script = r#"asked = call_tool("request_secret", {"name": "K", "reason": "the test reads it"})
if asked["is_error"]:
    fail(asked["content"])
call_tool("process", {"action": "start", "command": "echo background=$K"})
used = call_tool("bash", {"command": "echo \"echoed=$K\"; printf 'reversed=%s\\n' \"$(printf %s \"$K\" | rev)\""})
print(used["content"])"#;
    json!({"id": "ask", "name": "codemode", "arguments": {"script": script}})
}

/// A command that says whether `K` is set.
fn check_unset() -> Value {
    json!({"id": "after", "name": "bash", "arguments": {"command": "echo \"after=${K-unset}\""}})
}

/// A script that ignores its command's failure, whose output has the value
/// given, which the command makes from `reversed`.
fn fail_silently(reversed: &str) -> Value {
    let command = format!("echo \"failed=$(printf %s {reversed} | rev)\"; exit 3");
    let script = format!("call_tool(\"bash\", {})", json!({"command": command}));
    json!({"id": "silent", "name": "codemode", "arguments": {"script": script}})
}

/// The lines starting with one of `prefixes` of what call `id` returned to
/// the agent in `session`, as its file saved it.
fn result_lines(
    sandbox: &Sandbox,
    session: &SessionId,
    id: &str,
    prefixes: &[&str],
) -> Vec<String> {
    let result = sandbox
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
        .find_map(|message| {
            let result = message.get("ToolResult")?;
            (result["id"] == id).then(|| result["content"].as_str().unwrap_or_default().to_owned())
        })
        .unwrap_or_default();
    result
        .lines()
        .map(str::trim)
        .filter(|line| prefixes.iter().any(|prefix| line.starts_with(prefix)))
        .map(str::to_owned)
        .collect()
}

/// Polls until `session`'s turn waits for a person, and returns the ask.
async fn waiting_ask(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
) -> rho_protocol::InputRequest {
    sandbox
        .poll_until("the turn to ask for the secret", async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap();
            let job = jobs.jobs.into_iter().find(|job| {
                job.session.as_ref() == Some(session) && job.state == JobState::WaitingForInput
            })?;
            job.live?.inputs.into_iter().next()
        })
        .await
}

// Covers: in a session whose client masks secret asks, the agent's
// `request_secret` opens one clients see as the variable and reason; the
// value a person gives reaches the commands the turn runs as that variable,
// while the agent sees `[secret K]` wherever a command echoes it, a
// background process's notification and the error a silent script reports
// included; the next turn's commands no longer get it; and the value lands
// nowhere the daemon writes: not the session's file, nor the log. A session
// whose client does not mask them has no such tool, so its agent never asks.
// Owner: daemon session secrets.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_given_secret_reaches_commands_for_the_turn_and_nothing_else() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "");
    let client = sandbox.start_daemon("tool-call").await;

    let unmasked = sandbox.new_session(&client).await;
    sandbox
        .prompt_tool_call(&client, &unmasked, &ask_then_use())
        .await;
    let unmasked_job = settled_job(&sandbox, &client, &unmasked).await;

    let session = sandbox
        .new_session_with_setup(
            &client,
            SessionSetup {
                session_secret_asks: SecretAsks::Shown,
                ..SessionSetup::default()
            },
        )
        .await;
    sandbox
        .prompt_tool_call(&client, &session, &ask_then_use())
        .await;
    let request = waiting_ask(&sandbox, &client, &session).await;
    client
        .request::<SessionAnswer>(&SessionAnswerParams::new(
            session.clone(),
            request.id,
            InputAnswer::Secret {
                value: SecretValue::new(VALUE),
            },
        ))
        .await
        .unwrap();
    settled_job(&sandbox, &client, &session).await;
    let during = result_lines(&sandbox, &session, "ask", &["echoed=", "reversed="]);
    sandbox
        .prompt_tool_call(&client, &session, &check_unset())
        .await;
    settled_job(&sandbox, &client, &session).await;
    let after = result_lines(&sandbox, &session, "after", &["after="]);
    let reversed: String = VALUE.chars().rev().collect();
    sandbox
        .prompt_tool_call(&client, &session, &fail_silently(&reversed))
        .await;
    settled_job(&sandbox, &client, &session).await;
    let silent = result_lines(&sandbox, &session, "silent", &["failed="]);
    let saved = serde_json::to_string(&sandbox.session_records(&session)).unwrap();

    assert_eq!(
        (
            unmasked_job.state,
            request.ask,
            during,
            after,
            silent,
            saved.contains("background=[secret K]"),
            files_holding(sandbox.workspace.parent().unwrap(), VALUE),
        ),
        (
            JobState::Completed,
            Ask::SessionSecret(SessionSecretAsk::new(
                "K",
                Some("the test reads it".to_owned())
            )),
            vec![
                "echoed=[secret K]".to_owned(),
                format!("reversed={reversed}")
            ],
            vec!["after=unset".to_owned()],
            vec!["failed=[secret K]".to_owned()],
            true,
            Vec::<String>::new(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
