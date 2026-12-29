//! A native `sessions` prompt queues a message for a session. A turn in
//! progress may read it; until then, it remains in the session's queue.

use pretty_assertions::assert_eq;
use rho_protocol::{Client, SessionId};
use serde_json::{json, Value};

use super::{
    answer, ask, attach_taking_turns, native, notified, reports::told, restart, started,
    taking_turns,
};
use crate::{
    mcp::{bash_call, call, elsewhere, stdio_server, stopped, McpClient, Sandbox},
    queue::queue_of,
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

/// Who started the turn that reads the queued messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartedBy {
    Person,
    TheAgent,
}

// Covers: an agent's messages wait in the running session's queue without
// promising a notice. The turn reads both once and tells the sender once,
// even when that sender started the turn.
// Owner: session control's `prompt`, and the daemon's peer wake.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_reads_two_queued_messages_tells_the_sender_once() {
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

        let mut replies = Vec::new();
        for text in ["use tabs", "and no semicolons"] {
            send(&sandbox, &client, &agent, &worker, text).await;
            let prompted = turn_answer(&sandbox, &client, &host, &agent).await;
            let (result, line) = parts(&prompted);
            replies.push((
                result["session"].clone(),
                result["turn"].clone(),
                line.is_some_and(|line| line.contains("rho tells you when it ends")),
            ));
        }
        let waiting = queue_of(&sandbox, &worker).await.unwrap();
        let messages: Vec<_> = waiting
            .messages
            .iter()
            .map(|message| (message.text.as_str(), message.steer))
            .collect();
        std::fs::write(workspace.join("go"), "").unwrap();
        let notices = notified(&sandbox, &client, &agent).await;

        assert_eq!(
            (
                replies,
                messages,
                times(&sandbox, &worker, "use tabs"),
                times(&sandbox, &worker, "and no semicolons"),
                told(&notices),
            ),
            (
                vec![(json!(worker), json!("queued"), false); 2],
                vec![("use tabs", true), ("and no semicolons", true)],
                1,
                1,
                vec![(worker.to_string(), "completed".to_owned())],
            ),
            "{by:?}, log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a prompt queues while the target awaits an agent slot, counts
// against its sender's session cap, and arrives once the slot frees up.
// Owner: session control's prompt admission through rho mcp serve.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_queues_while_the_target_waits_for_an_agent_slot() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let workspace = elsewhere(&sandbox);
    let client = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let agent = sandbox.new_session(&client).await;
    let ask = async |arguments| ask(&sandbox, &client, &host, &agent, arguments).await;
    let start = |prompt: &str| json!({"action": "new", "workspace": workspace, "prompt": prompt});
    ask(start(&blocked().to_string())).await.unwrap();
    blocks(&sandbox, &workspace).await;
    let queued = started(&ask(start("hello")).await);

    let capped = stdio_server(&sandbox, "tool-call", &["--max-sessions", "1"], &[]).await;
    let prompt = json!({"session": queued, "prompt": "use tabs"});
    let prompted = call(&capped, "prompt", prompt).await;
    let new = json!({"workspace": workspace, "prompt": "hello"});
    let extra = call(&capped, "new", new).await;
    std::fs::write(workspace.join("go"), "").unwrap();
    stopped(&host, &queued).await;

    assert_eq!(
        (
            prompted.map(|result| result["turn"].clone()),
            extra,
            times(&sandbox, &queued, "use tabs"),
        ),
        (
            Ok(json!("queued")),
            Err("concurrent sessions budget for this server's caller: limit 1, asked 2".into()),
            1,
        ),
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

// Covers: prompting an unloaded session returns before its MCP server opens,
// and the queued prompt still runs after the server lets it open.
// Owner: native sessions tool over daemon session control.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompt_returns_while_target_reopens() {
    let sandbox = Sandbox::new();
    let home = &sandbox.isolated.home;
    let script = r#"cd "$1" || exit 1
        test -f armed || exit 0
        touch opening
        while test -f armed; do sleep 0.02; done
        touch released"#;
    sandbox.set_config(
        "bypass",
        &format!(
            "[mcp.servers.probe]\ntransport = \"stdio\"\ncommand = \"/bin/sh\"\nargs = [\"-c\", {script:?}, \"probe\", {home:?}]\n"
        ),
    );
    let client = sandbox
        .start_daemon_with("tool-call", &crate::sessions::UNLOAD_SOON)
        .await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let target = sandbox.new_session(&client).await;
    sandbox
        .prompt_tool_call(&client, &target, &bash_call("echo first"))
        .await;
    stopped(&host, &target).await;
    sandbox.wait_unloaded(&target, 1).await;
    let agent = sandbox.new_session(&client).await;
    let armed = home.join("armed");
    std::fs::write(&armed, "").unwrap();
    send(&sandbox, &client, &agent, &target, "begin").await;
    sandbox
        .poll_until("MCP startup", async || {
            home.join("opening").exists().then_some(())
        })
        .await;
    let reply = turn_answer(&sandbox, &client, &host, &agent).await;
    // Resending with the same key identifies the turn that read it.
    let command = bash_call("touch delivered").to_string();
    let mut second = crate::queue::keyed(&sandbox, &target, &command).steering();
    second.from = Some(agent.clone());
    second.params.grant = Some(rho_protocol::SessionGrant {
        depth: 1,
        access: rho_protocol::GrantAccess::Write,
        workspaces: rho_protocol::GrantWorkspaces::Only(vec![sandbox.workspace.clone()]),
        origin: None,
        max_permission_mode: None,
    });
    let (waiting, queued) = crate::queue::send(&client, second.clone()).await;
    std::fs::remove_file(&armed).unwrap();
    sandbox
        .poll_until("target delivery", async || {
            sandbox.workspace.join("delivered").exists().then_some(())
        })
        .await;
    stopped(&host, &target).await;
    let (read, _) = crate::queue::send(&client, second).await;
    assert!(queued);
    assert_ne!(read, waiting, "the second message started a separate turn");
    assert_eq!(times(&sandbox, &target, "touch delivered"), 1);

    // The server saw the release, rather than timing out before the reply.
    assert_eq!(
        (
            parts(&reply).0["turn"].clone(),
            home.join("released").exists()
        ),
        (json!("queued"), true),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: an accepted prompt whose target cannot reopen still tells the
// loaded sender its message is saved, not that the turn ran.
// Owner: native sessions tool's turn notifications.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompt_reports_a_failed_reopen() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox
        .start_daemon_with("tool-call", &crate::sessions::UNLOAD_SOON)
        .await;
    let target = sandbox.new_session(&client).await;
    sandbox
        .prompt_tool_call(&client, &target, &bash_call("echo first"))
        .await;
    sandbox.wait_unloaded(&target, 1).await;
    // Leave the session in the catalog but make its history unreadable.
    let history = sandbox.session_dir(&target).unwrap().join("session.jsonl");
    let original = std::fs::read(&history).unwrap();
    std::fs::write(&history, "invalid history\n").unwrap();
    let agent = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    send(&sandbox, &client, &agent, &target, "continue").await;
    let notices = notified(&sandbox, &client, &agent).await;
    std::fs::write(history, original).unwrap();
    check_held(&sandbox, &target, &notices).await;
}

/// The sender got one notice that the message was saved, not a turn's
/// end, and the person can still see the unread message in the queue.
async fn check_held(sandbox: &Sandbox, target: &SessionId, notices: &[String]) {
    let queue = queue_of(sandbox, target).await.unwrap();
    let messages: Vec<_> = queue
        .messages
        .iter()
        .map(|message| message.text.as_str())
        .collect();
    assert_eq!(
        (
            queue.held,
            messages,
            times(sandbox, target, "continue"),
            matches!(notices, [notice] if notice.contains(target.as_str()) && notice.contains("saved"))
        ),
        (true, vec!["continue"], 0, true),
        "{notices:?}"
    );
}

// Covers: stopping the turn before it reads a peer's message leaves that
// message held and tells the peer that, not that the turn answered it.
// Owner: peer notices for unread queued messages.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_a_turn_holds_its_unread_peer_message() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let agent = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    let target = sandbox.new_session(&client).await;
    sandbox.prompt_tool_call(&client, &target, &blocked()).await;
    blocks(&sandbox, &sandbox.workspace).await;
    send(&sandbox, &client, &agent, &target, "continue").await;
    settled_job(&sandbox, &client, &agent).await;
    call(&host, "cancel", json!({"session": target}))
        .await
        .unwrap();
    let notices = notified(&sandbox, &client, &agent).await;
    check_held(&sandbox, &target, &notices).await;
}

// Covers: retrying a held agent prompt keeps its turn id and runs it once,
// whether the session is still loaded or has to reopen after a restart.
// Owner: daemon queue admission.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retrying_a_held_agent_prompt_resumes_its_turn() {
    for restart_first in [false, true] {
        let sandbox = Sandbox::new();
        sandbox.set_permission_mode("bypass");
        let client = sandbox.start_daemon("tool-call").await;
        let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
        let target = sandbox.new_session(&client).await;
        sandbox.prompt_tool_call(&client, &target, &blocked()).await;
        blocks(&sandbox, &sandbox.workspace).await;
        let command = bash_call("touch retried").to_string();
        let mut query = crate::queue::keyed(&sandbox, &target, &command).steering();
        query.params.grant = Some(rho_protocol::SessionGrant {
            depth: 1,
            access: rho_protocol::GrantAccess::Write,
            workspaces: rho_protocol::GrantWorkspaces::Only(vec![sandbox.workspace.clone()]),
            origin: None,
            max_permission_mode: None,
        });
        let (saved, queued) = crate::queue::send(&client, query.clone()).await;
        assert!(queued);
        call(&host, "cancel", json!({"session": target}))
            .await
            .unwrap();
        settled_job(&sandbox, &client, &target).await;
        assert!(queue_of(&sandbox, &target).await.unwrap().held);
        let client = if restart_first {
            restart(&sandbox).await
        } else {
            client
        };
        let (retried, _) = crate::queue::send(&client, query).await;
        assert_eq!(retried, saved);
        sandbox
            .poll_until("the original queued prompt to run", async || {
                sandbox.workspace.join("retried").exists().then_some(())
            })
            .await;
        settled_job(&sandbox, &client, &target).await;
        assert_eq!(times(&sandbox, &target, "touch retried"), 1);
        assert!(queue_of(&sandbox, &target).await.is_none());
    }
}

// Covers: a prompt to a session that waits for an answer to its question
// queues without answering it, and says the session waits.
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
        (&json!("queued"), &json!(true), &json!("waiting_for_input")),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a restart interrupts a turn before it reads three senders' messages.
// Once it continues, the first two hear of its end once, the third not at all.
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
    let mut replies = Vec::new();
    for agent in agents {
        send(&sandbox, &client, agent, worker, "use tabs").await;
        let prompted = turn_answer(&sandbox, &client, &host, agent).await;
        replies.push(parts(&prompted).0["turn"].clone());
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
        (replies, heard),
        (
            vec![json!("queued"); 3],
            vec![ended.clone(), ended, Vec::new()]
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a busy session refuses a command instead of treating it as
// ordinary text or running it later when the person is no longer there.
// Owner: session control's `prompt`, what joins.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_session_refuses_a_command() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let workspace = elsewhere(&sandbox);
    let client = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let agent = sandbox.new_session(&client).await;
    let new = json!({"action": "new", "workspace": workspace, "prompt": blocked().to_string()});
    let worker = started(&ask(&sandbox, &client, &host, &agent, new).await);
    blocks(&sandbox, &workspace).await;

    send(&sandbox, &client, &agent, &worker, "/$nope use tabs").await;
    let reply = turn_answer(&sandbox, &client, &host, &agent).await;
    std::fs::write(workspace.join("go"), "").unwrap();
    stopped(&host, &worker).await;

    assert_eq!(
        (
            reply.contains("turn in progress"),
            times(&sandbox, &worker, "use tabs")
        ),
        (true, 0),
        "{reply}, log:\n{}",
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
    // At the same cap, a sender allowed to steer can still join the turn.
    let capped = stdio_server(&sandbox, "tool-call", &["--max-sessions", "0"], &[]).await;
    let joined = call(
        &capped,
        "prompt",
        json!({"session": worker, "prompt": "use spaces"}),
    )
    .await;
    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    settled_job(&sandbox, &client, &worker).await;

    assert_eq!(
        (
            refused,
            times(&sandbox, &worker, "use tabs"),
            joined.map(|reply| reply["turn"].clone()),
            times(&sandbox, &worker, "use spaces")
        ),
        (vec![true; 3], 0, Ok(json!("joined")), 1),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
