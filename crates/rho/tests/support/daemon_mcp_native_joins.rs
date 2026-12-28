//! `prompt` from the native `sessions` tool to a session whose turn already
//! runs: the message joins that turn, or starts the next one once the turn
//! ends without taking it, and goes in once either way.

use pretty_assertions::assert_eq;
use rho_protocol::{Client, SessionId};
use serde_json::{json, Value};

use super::{
    answer, ask, attach_taking_turns, native, notified, reports::told, restart, started,
    taking_turns,
};
use crate::{
    mcp::{
        bash_call, call, daemon_logging_waits, elsewhere, stdio_server, stopped,
        waits_to_try_again, McpClient, Sandbox,
    },
    sessions::settled_job,
};

/// A bash call that says it started, blocks until `go` exists, then says it
/// ended.
pub(super) fn blocked() -> Value {
    bash_call("touch started; while [ ! -e go ]; do sleep 0.02; done; touch ended")
}

/// Waits until the turn [`blocked`] runs in `workspace` blocks.
pub(super) async fn blocks(sandbox: &Sandbox, workspace: &std::path::Path) {
    sandbox
        .poll_until("the turn's command to start", async || {
            workspace.join("started").exists().then_some(())
        })
        .await;
}

/// How many of the messages `session` saved hold `text`.
pub(super) fn times(sandbox: &Sandbox, session: &SessionId, text: &str) -> usize {
    sandbox
        .session_records(session)
        .iter()
        .filter_map(|record| record["transition"]["delta"]["appended_history"].as_array())
        .flatten()
        .filter(|message| message.get("User").is_some() && message.to_string().contains(text))
        .count()
}

/// What `agent`'s turn answered, once it ended. Unlike [`answer`], it does not
/// wait for the turns that are to tell the agent of their end.
pub(super) async fn turn_answer(
    sandbox: &Sandbox,
    client: &Client,
    host: &McpClient,
    agent: &SessionId,
) -> String {
    settled_job(sandbox, client, agent).await;
    let now = json!({"session": agent, "timeout_secs": 0});
    let waited = call(host, "wait", now).await.unwrap();
    match waited["outcome"]["text"].as_str() {
        Some(text) => text.to_owned(),
        None => panic!("{agent} ended without an answer: {waited}"),
    }
}

/// A tool result: its JSON, then the line after it.
fn parts(answer: &str) -> (Value, Option<&str>) {
    let (json, line) = match answer.split_once('\n') {
        Some((json, line)) => (json, Some(line)),
        None => (answer, None),
    };
    (
        serde_json::from_str(json).unwrap_or_else(|_| panic!("{answer}")),
        line,
    )
}

/// Whether a joined prompt's last line says that rho tells the caller of the
/// turn's end, rather than that it will not.
fn hears(line: Option<&str>) -> bool {
    line.is_some_and(|line| line.contains("rho tells you when it ends"))
}

/// Who started the turn an agent's prompt joins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartedBy {
    Person,
    TheAgent,
}

// Covers: an agent's prompts to a session whose turn runs join that turn,
// each saying so and that the agent hears of its end; the turn reads each
// message once, and the agent, idle by then, is told of the end exactly once
// for both, whether a person or the agent's own earlier call started the
// turn. Kills: a prompt refused as busy, a message sent twice, an agent told
// once per message, or never.
// Owner: session control's `prompt`, and the daemon's peer wake.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_joins_the_running_turn_and_hears_its_end_once() {
    for by in [StartedBy::Person, StartedBy::TheAgent] {
        let sandbox = Sandbox::new();
        sandbox.set_permission_mode("bypass");
        let client = sandbox.start_daemon("tool-call").await;
        let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
        let agent = sandbox
            .new_session_with_setup(&client, taking_turns())
            .await;
        let (worker, workspace) = match by {
            StartedBy::Person => {
                let worker = sandbox.new_session(&client).await;
                sandbox.prompt_tool_call(&client, &worker, &blocked()).await;
                (worker, sandbox.workspace.clone())
            }
            StartedBy::TheAgent => {
                let workspace = elsewhere(&sandbox);
                let new = json!({
                    "action": "new", "workspace": workspace, "prompt": blocked().to_string(),
                });
                sandbox
                    .prompt_tool_call(&client, &agent, &native(new))
                    .await;
                let (new, _) = parts(&turn_answer(&sandbox, &client, &host, &agent).await);
                (started(&Ok(new)), workspace)
            }
        };
        blocks(&sandbox, &workspace).await;

        let mut joined = Vec::new();
        for text in ["use tabs", "and no semicolons"] {
            send(&sandbox, &client, &agent, &worker, text).await;
            let prompted = turn_answer(&sandbox, &client, &host, &agent).await;
            let (result, line) = parts(&prompted);
            joined.push((
                result["session"].clone(),
                result["turn"].clone(),
                hears(line),
            ));
        }
        std::fs::write(workspace.join("go"), "").unwrap();
        let notices = notified(&sandbox, &client, &agent).await;

        assert_eq!(
            (
                joined,
                times(&sandbox, &worker, "use tabs"),
                times(&sandbox, &worker, "and no semicolons"),
                told(&notices),
            ),
            (
                vec![(json!(worker), json!("joined"), true); 2],
                1,
                1,
                vec![(worker.to_string(), "completed".to_owned())],
            ),
            "{by:?}, log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a prompt to a session whose turn is queued for the agent budget,
// which takes neither a prompt nor a steer, waits in the call and goes in
// once when the turn gets its slot, rather than failing. Kills: a prompt
// that gives up at the first two refusals, or sends its message with each
// try.
// Owner: session control's `prompt`, its tries.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_waits_out_a_turn_that_takes_no_input_yet() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let workspace = elsewhere(&sandbox);
    let (_daemon, client) = daemon_logging_waits(&sandbox).await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let agent = sandbox.new_session(&client).await;
    let ask = async |arguments| ask(&sandbox, &client, &host, &agent, arguments).await;
    let start = |prompt: &str| json!({"action": "new", "workspace": workspace, "prompt": prompt});
    ask(start(&blocked().to_string())).await.unwrap();
    blocks(&sandbox, &workspace).await;
    let queued = started(&ask(start("hello")).await);

    let prompt = json!({"action": "prompt", "session": queued, "prompt": "use tabs"});
    sandbox
        .prompt_tool_call(&client, &agent, &native(prompt))
        .await;
    waits_to_try_again(&sandbox).await;
    std::fs::write(workspace.join("go"), "").unwrap();
    let prompted: Value = serde_json::from_str(&answer(&host, &agent).await).unwrap();
    settled_job(&sandbox, &client, &queued).await;

    assert_eq!(
        (&prompted["session"], times(&sandbox, &queued, "use tabs"),),
        (&json!(queued), 1),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: calls one caller makes at the same time: no more starts go through
// than its cap allows, and messages to one session each go in once. Kills: two
// starts that both take the last slot.
// Owner: session control's cap and `prompt`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn calls_at_once_stay_within_the_cap_and_go_in_once() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &["--max-sessions", "2"], &[]).await;
    let new = json!({"workspace": sandbox.workspace, "prompt": blocked().to_string()});
    let new = || call(&host, "new", new.clone());

    let (a, b, c, d) = tokio::join!(new(), new(), new(), new());
    let (ran, refused): (Vec<_>, Vec<_>) = [a, b, c, d].into_iter().partition(Result::is_ok);
    let session = started(&ran[0]);
    let send = |text| call(&host, "prompt", json!({"session": session, "prompt": text}));
    let sent = tokio::join!(send("use tabs"), send("no semicolons"), send("be brief"));
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    settled_job(&sandbox, &client, &session).await;

    let over = Err("concurrent sessions budget for this server's caller: limit 2, asked 3".into());
    assert_eq!(
        (
            ran.len(),
            refused,
            [sent.0, sent.1, sent.2].map(|sent| sent.map(drop)),
            ["use tabs", "no semicolons", "be brief"].map(|text| times(&sandbox, &session, text)),
        ),
        (2, vec![over; 2], [Ok(()), Ok(()), Ok(())], [1; 3]),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// A session's `sessions` call that prompts `session` with `text`.
async fn send(
    sandbox: &Sandbox,
    client: &Client,
    from: &SessionId,
    session: &SessionId,
    text: &str,
) {
    let prompt = json!({"action": "prompt", "session": session, "prompt": text});
    sandbox
        .prompt_tool_call(client, from, &native(prompt))
        .await;
}

// Covers: a prompt to a session that waits for an answer to its question
// joins the turn without answering it, and says the session waits.
// Owner: session control's `prompt`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_does_not_answer_the_question_a_session_waits_on() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let agent = sandbox.new_session(&client).await;
    let asks = json!({
        "id": "ask",
        "name": "questionnaire",
        "arguments": {"questions": [{"id": "color", "question": "Which color?", "choices": ["Red", "Blue"]}]},
    });
    let new =
        json!({"action": "new", "workspace": elsewhere(&sandbox), "prompt": asks.to_string()});
    let worker = started(&ask(&sandbox, &client, &host, &agent, new).await);
    stopped(&host, &worker).await;

    send(&sandbox, &client, &agent, &worker, "use tabs").await;
    let (prompted, _) = parts(&answer(&host, &agent).await);
    let waits = json!({"action": "wait", "session": worker, "timeout_secs": 0});
    let waited = ask(&sandbox, &client, &host, &agent, waits).await.unwrap();

    assert_eq!(
        (
            &prompted["turn"],
            &prompted["waiting_for_input"],
            &waited["state"],
        ),
        (&json!("joined"), &json!(true), &json!("waiting_for_input")),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: three agents join one turn, which tells two of them of its end and
// says so to each, and a restart interrupts it: once it continued and ended,
// each of the two hears of that end once, and the third, told to `wait`,
// hears nothing. Kills: a joined agent forgotten across a restart, told of
// the interruption too, or promised a notice that never comes.
// Owner: daemon wake for joined turns, across a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_two_agents_joined_tells_both_of_its_end_across_a_restart() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let mut sessions = Vec::new();
    for _ in 0..4 {
        sessions.push(
            sandbox
                .new_session_with_setup(&client, taking_turns())
                .await,
        );
    }
    let (worker, agents) = sessions.split_first().unwrap();
    sandbox.prompt_tool_call(&client, worker, &blocked()).await;
    blocks(&sandbox, &sandbox.workspace).await;
    let mut promised = Vec::new();
    for agent in agents {
        send(&sandbox, &client, agent, worker, "use tabs").await;
        let prompted = turn_answer(&sandbox, &client, &host, agent).await;
        promised.push(hears(parts(&prompted).1));
    }

    let client = restart(&sandbox).await;
    attach_taking_turns(&sandbox, &client, worker).await;
    settled_job(&sandbox, &client, worker).await;
    let mut heard = Vec::new();
    for agent in &agents[..2] {
        attach_taking_turns(&sandbox, &client, agent).await;
        heard.push(told(&notified(&sandbox, &client, agent).await));
    }
    // Attached before it is prompted, so a notice owed to it would be saved
    // by the time that turn ended.
    attach_taking_turns(&sandbox, &client, &agents[2]).await;
    sandbox.prompt(&client, &agents[2]).await.unwrap();
    settled_job(&sandbox, &client, &agents[2]).await;
    heard.push(told(&super::session_notifications(&sandbox, &agents[2])));

    let ended = vec![(worker.to_string(), "completed".to_owned())];
    assert_eq!(
        (promised, heard),
        (
            vec![true, true, false],
            vec![ended.clone(), ended, Vec::new()]
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a prompt that is a command, to a session whose turn runs, joins no
// turn, which would read it as text: it waits in the call and starts the
// session's next turn. Kills: `/compact` handed to the model as words.
// Owner: session control's `prompt`, what joins.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_starts_the_next_turn_rather_than_joining_one() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let workspace = elsewhere(&sandbox);
    let (_daemon, client) = daemon_logging_waits(&sandbox).await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let agent = sandbox.new_session(&client).await;
    let new = json!({"action": "new", "workspace": workspace, "prompt": blocked().to_string()});
    let worker = started(&ask(&sandbox, &client, &host, &agent, new).await);
    blocks(&sandbox, &workspace).await;

    send(&sandbox, &client, &agent, &worker, "/$nope use tabs").await;
    waits_to_try_again(&sandbox).await;
    std::fs::write(workspace.join("go"), "").unwrap();
    let (prompted, _) = parts(&answer(&host, &agent).await);
    settled_job(&sandbox, &client, &worker).await;

    assert_eq!(
        (&prompted["turn"], times(&sandbox, &worker, "use tabs")),
        (&json!("started"), 1),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: the daemon dies while an outside agent's prompt is under way in
// it, so nothing says whether the session got the message: the agent is told
// that it may have arrived and to look first, not that it was not sent.
// Kills: an agent that sends its message twice after a lost answer.
// Owner: `rho mcp serve`'s calls, a lost answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_whose_answer_is_lost_says_the_message_may_have_arrived() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let workspace = elsewhere(&sandbox);
    let (mut daemon, _client) = daemon_logging_waits(&sandbox).await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let new = json!({"workspace": workspace, "prompt": blocked().to_string()});
    let worker = started(&call(&host, "new", new).await);
    blocks(&sandbox, &workspace).await;

    let (prompted, ()) = tokio::join!(
        call(
            &host,
            "prompt",
            // A command, which waits out the turn in the daemon.
            json!({"session": worker, "prompt": "/$nope"})
        ),
        async {
            waits_to_try_again(&sandbox).await;
            daemon.kill().unwrap();
            daemon.wait().unwrap();
        }
    );
    std::fs::write(workspace.join("go"), "").unwrap();
    // The killed daemon left the command running: it must see `go` before the
    // sandbox removes its folder.
    sandbox
        .poll_until("the command to end", async || {
            workspace.join("ended").exists().then_some(())
        })
        .await;

    assert_eq!(
        prompted,
        Err(format!(
            "whether session {worker} got the message is unknown: rho daemon closed the \
             connection; it may have arrived, so look with `read` or `wait` before sending it again"
        )),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: an agent held to a permission mode sends a message to a session
// whose turn runs in a more permissive one: it is refused, saying so, and
// never arrives, whether by `steer`, by `prompt`, or by a `prompt` at the
// limit on running sessions, which can only join. Kills: an agent held to
// `plan` that steers a turn in `bypass`.
// Owner: daemon steer, the sender's mode cap.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_joins_no_turn_above_its_senders_permission_mode() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let worker = sandbox.new_session(&client).await;
    sandbox.prompt_tool_call(&client, &worker, &blocked()).await;
    blocks(&sandbox, &sandbox.workspace).await;
    let scope = json!({"access": "write", "workspaces": "any", "max_mode": "plan"}).to_string();
    let held = [("RHO_SESSION_SCOPE", scope.as_str())];

    let mut refused = Vec::new();
    for (tool, limits) in [
        ("steer", &[][..]),
        ("prompt", &[][..]),
        ("prompt", &["--max-sessions", "0"][..]),
    ] {
        let host = stdio_server(&sandbox, "tool-call", limits, &held).await;
        let message = json!({"session": worker, "prompt": "use tabs"});
        let error = call(&host, tool, message).await.unwrap_err();
        refused.push(error.contains("more permissive than the plan"));
    }
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    settled_job(&sandbox, &client, &worker).await;

    assert_eq!(
        (refused, times(&sandbox, &worker, "use tabs")),
        (vec![true; 3], 0),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
