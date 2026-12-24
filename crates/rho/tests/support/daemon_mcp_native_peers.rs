//! Sessions that did not start each other, talking through the native
//! `sessions` tool: two sessions a person opened prompt each other in reply
//! until the peer conversation budget refuses a hop, and a reporting
//! session another session prompts tells that session how the turn ended.

use pretty_assertions::assert_eq;
use rho_protocol::{Client, SessionId};
use serde_json::{json, Value};

use super::{
    children, native, notified_times, report, script, session_in, taking_turns, told, tool_call,
    workspace_named, write_agent, Children,
};
use crate::{mcp::Sandbox, sessions::settled_job};

/// The `sessions` call that prompts `session`.
fn prompt(session: &str) -> Value {
    native(json!({"action": "prompt", "session": session, "prompt": "hello"}))
}

/// The `sessions` call that prompts the session the notice names: a reply.
fn reply() -> Value {
    prompt("$NOTIFIED_SESSION")
}

/// The messages `session` saved, each as its record holds it.
fn messages(sandbox: &Sandbox, session: &SessionId) -> Vec<Value> {
    sandbox
        .session_records(session)
        .iter()
        .flat_map(|record| {
            record["transition"]["delta"]["appended_history"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .collect()
}

/// What each tool call of `session` that failed answered, in order.
fn failures(sandbox: &Sandbox, session: &SessionId) -> Vec<String> {
    messages(sandbox, session)
        .iter()
        .map(|message| &message["ToolResult"])
        .filter(|result| result["status"] == "Failed")
        .filter_map(|result| result["content"].as_str().map(str::to_owned))
        .collect()
}

/// How many prompts `session` took.
fn prompts(sandbox: &Sandbox, session: &SessionId) -> usize {
    messages(sandbox, session)
        .iter()
        .filter(|message| message.get("User").is_some())
        .count()
}

/// The refusal of `from`'s prompt of `to` at `limit` hops.
fn refused(from: &SessionId, to: &SessionId, limit: u32) -> String {
    format!(
        "could not prompt {to}: peer conversation budget: limit {limit}, asked {}; sessions \
         {from} and {to} have prompted each other in reply {limit} times since a person last \
         prompted either, and a person's prompt to either starts the count over (the limit is \
         `behavior.max_peer_conversation_hops` in config.toml)",
        limit + 1
    )
}

/// Two sessions a person opened, which take the daemon's turns.
async fn two_people(sandbox: &Sandbox, client: &Client) -> (SessionId, SessionId) {
    (
        sandbox.new_session_with_setup(client, taking_turns()).await,
        sandbox.new_session_with_setup(client, taking_turns()).await,
    )
}

// Covers: two sessions a person opened, neither started by the other: A
// prompts B, and each of B's turn ends wakes A, which prompts B again. With
// no person in between, the 21st reply is refused, naming the budget, its
// default limit of 20, the hops asked, both sessions and the setting, and
// no turn of B starts for it. A miss lets the two talk forever.
// Owner: daemon peer conversation budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_reply_past_the_default_budget_is_refused() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let (a, b) = two_people(&sandbox, &client).await;
    let mut steps = vec![vec![prompt(b.as_str())]];
    steps.extend(std::iter::repeat_with(|| vec![reply()]).take(21));

    sandbox
        .prompt_tool_call(&client, &a, &json!({ "script": steps }))
        .await;
    notified_times(&sandbox, &client, &a, 21).await;

    assert_eq!(
        (failures(&sandbox, &a), prompts(&sandbox, &b)),
        (vec![refused(&a, &b, 20)], 21),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: with `behavior.max_peer_conversation_hops = 2`, A has replied to B
// twice when a person prompts B, while B's last reply waits for A's turn.
// A's reply to that is the conversation's first again, and only its third
// after the person's prompt is refused. A miss refuses a pair a person just
// spoke to, or ignores the setting.
// Owner: daemon peer conversation budget, a person's prompt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_prompt_to_either_session_starts_the_count_over() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "max_peer_conversation_hops = 2\n");
    let client = sandbox.start_daemon("tool-call").await;
    let (a, b) = two_people(&sandbox, &client).await;
    let blocked = sandbox.workspace.join("blocked");
    let go = sandbox.workspace.join("go");
    // A's third turn holds after its reply, so B's answer to it waits.
    let hold = tool_call(
        "hold",
        "bash",
        json!({
            "command":
                format!(
                    "touch {}; while [ ! -e {} ]; do sleep 0.02; done",
                    blocked.display(),
                    go.display()
                )
        }),
    );
    let steps = [
        vec![prompt(b.as_str())],
        vec![reply()],
        vec![reply(), hold],
        vec![reply()],
        vec![reply()],
        vec![reply()],
    ];

    sandbox
        .prompt_tool_call(&client, &a, &json!({ "script": steps }))
        .await;
    sandbox
        .poll_until("A to hold with B's third turn ended", async || {
            (blocked.exists() && prompts(&sandbox, &b) == 3).then_some(())
        })
        .await;
    settled_job(&sandbox, &client, &b).await;
    sandbox.prompt(&client, &b).await.unwrap();
    settled_job(&sandbox, &client, &b).await;
    std::fs::write(&go, "").unwrap();
    notified_times(&sandbox, &client, &a, 5).await;

    assert_eq!(
        (failures(&sandbox, &a), prompts(&sandbox, &b)),
        (vec![refused(&a, &b, 2)], 6),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session prompting a session it started each time that session's
// turn ends, more often than `behavior.max_peer_conversation_hops` allows,
// is never refused: a worker's turns end its work, and its starter decides
// whether to go on. A miss stops a lead's back-and-forth with its own
// worker.
// Owner: daemon peer conversation budget, a session and one it started.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_and_one_it_started_take_no_hops() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "max_peer_conversation_hops = 2\n");
    let workspace = workspace_named(&sandbox, "worker-work");
    let client = sandbox.start_daemon("tool-call").await;
    let lead = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    let start = native(json!({"action": "new", "workspace": workspace, "prompt": "hello"}));
    let mut steps = vec![vec![start]];
    steps.extend(std::iter::repeat_with(|| vec![reply()]).take(4));

    sandbox
        .prompt_tool_call(&client, &lead, &json!({ "script": steps }))
        .await;
    notified_times(&sandbox, &client, &lead, 5).await;
    let worker = session_in(
        &children(&sandbox, &client, &lead, Children::Started, 1).await,
        None,
    );

    assert_eq!(
        (failures(&sandbox, &lead), prompts(&sandbox, &worker)),
        (Vec::<String>::new(), 5),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session another session started as an agent that reports to its
// starter, prompted by a third session: the turn's report reaches the
// starter once, and the session that prompted it is told how the turn
// ended, as no report. A miss leaves the prompter waiting on a turn it was
// told it would hear of, or tells the starter twice.
// Owner: daemon wake for started sessions, a prompter that is not the starter.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reporting_session_tells_a_prompter_that_did_not_start_it() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    write_agent(&sandbox, "reporter", "starter_hears: reports\n");
    let workspace = workspace_named(&sandbox, "reporter-work");
    let client = sandbox.start_daemon("tool-call").await;
    let (starter, prompter) = two_people(&sandbox, &client).await;
    let worker_steps = [vec![report("done")], vec![report("done")]];
    let start = native(json!({
        "action": "new",
        "workspace": workspace,
        "agent": "reporter",
        "prompt": script(&worker_steps),
    }));
    sandbox
        .prompt_tool_call(&client, &starter, &json!({ "script": [[start]] }))
        .await;
    notified_times(&sandbox, &client, &starter, 1).await;
    let worker = session_in(
        &children(&sandbox, &client, &starter, Children::Started, 1).await,
        None,
    );

    sandbox
        .prompt_tool_call(
            &client,
            &prompter,
            &json!({ "script": [[prompt(worker.as_str())]] }),
        )
        .await;
    let prompter_notices = notified_times(&sandbox, &client, &prompter, 1).await;
    let starter_notices = notified_times(&sandbox, &client, &starter, 2).await;

    let reported = (worker.to_string(), "completed, reporting done".to_owned());
    assert_eq!(
        (told(&starter_notices), told(&prompter_notices)),
        (
            vec![reported.clone(), reported],
            vec![(worker.to_string(), "completed".to_owned())]
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
