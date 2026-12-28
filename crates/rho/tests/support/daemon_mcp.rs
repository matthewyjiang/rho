//! `rho mcp serve` through the real binary: an MCP host drives a daemon
//! session in another workspace over stdio while a second daemon client
//! follows it, reading a session starts nothing of it, no tool can answer
//! the session's approvals, an MCP host answers a session's question (in
//! [`answer`]), the core's caps refuse with their budgets, a
//! read-only server refuses the tools that write, and the HTTP transport
//! refuses requests its tokens and origin rules do not allow. How a
//! session's caller context carries depth and scope through the server
//! into the sessions it starts is in [`caller`]; how every call goes
//! through the daemon, which counts each holder's sessions in one table, is
//! in [`act`]; a token driving a session a person opened is in [`reach`];
//! webhook watches are in
//! [`webhooks`]; a hub driving another machine's server is in [`remotes`];
//! an HTTP server upgrading in place is in [`upgrade`]; the HTTP server
//! saying the requests it refuses is in [`refusals`].

use std::{path::PathBuf, process::Stdio};

use pretty_assertions::assert_eq;
use rho_protocol::{methods::JobList, JobListParams, JobState, SessionEvent, SessionId};
use rmcp::{
    model::CallToolRequestParams,
    service::RunningService,
    transport::{
        streamable_http_client::StreamableHttpClientTransportConfig, StreamableHttpClientTransport,
        TokioChildProcess,
    },
    RoleClient, ServiceExt,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

use super::sessions::{settled_job, Follower, Sandbox, DEADLINE, UNLOAD_SOON};

#[path = "daemon_mcp_act.rs"]
mod act;

#[path = "daemon_mcp_answer.rs"]
mod answer;

#[path = "daemon_mcp_caller.rs"]
mod caller;

#[path = "daemon_mcp_listen.rs"]
mod listen;

#[path = "daemon_mcp_native.rs"]
mod native;

#[path = "daemon_mcp_reach.rs"]
mod reach;

#[path = "daemon_mcp_refusals.rs"]
mod refusals;

#[path = "daemon_mcp_remotes.rs"]
mod remotes;

#[path = "daemon_mcp_upgrade.rs"]
mod upgrade;

#[path = "daemon_mcp_webhooks.rs"]
mod webhooks;

type McpClient = RunningService<RoleClient, ()>;

/// A directory beside the sandbox's workspace for sessions to work in, so
/// the server, started in the workspace, drives a session elsewhere.
fn elsewhere(sandbox: &Sandbox) -> PathBuf {
    let dir = sandbox.isolated.home.join("elsewhere");
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// `rho mcp serve` over stdio, with the fixture in `mode`, `args`, and
/// `env`; the daemon it reaches starts on demand.
async fn stdio_server(
    sandbox: &Sandbox,
    mode: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> McpClient {
    let mut command = tokio::process::Command::from(sandbox.rho(mode));
    command
        .args(["mcp", "serve"])
        .args(args)
        .envs(env.iter().copied());
    let transport = TokioChildProcess::builder(command)
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
        .0;
    ().serve(transport).await.expect("the server initializes")
}

/// Calls `tool` with `arguments`: its JSON result, or the error the model
/// would read.
async fn call(client: &McpClient, tool: &str, arguments: Value) -> Result<Value, String> {
    let Value::Object(arguments) = arguments else {
        panic!("arguments are an object");
    };
    let result = tokio::time::timeout(
        DEADLINE,
        client.call_tool(CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments)),
    )
    .await
    .expect("the tool answers")
    .map_err(|error| error.to_string())?;
    let text = match result.content.first().and_then(|content| content.as_text()) {
        Some(text) => text.text.clone(),
        None => panic!("a text result, not {:?}", result.content),
    };
    if result.is_error == Some(true) {
        Err(text)
    } else {
        Ok(serde_json::from_str(&text).unwrap())
    }
}

/// A `tool-call` fixture prompt that runs `command` in bash.
fn bash(command: &str) -> String {
    bash_call(command).to_string()
}

/// The tool call [`bash`] prompts with, for a prompt a daemon client sends
/// itself.
fn bash_call(command: &str) -> Value {
    json!({"id": "bash", "name": "bash", "arguments": {"command": command}})
}

/// Waits through `host` until `session` stops, and returns the last `wait`.
async fn stopped(host: &McpClient, session: &SessionId) -> Value {
    let started = std::time::Instant::now();
    let mut cursor = Value::Null;
    loop {
        let mut arguments = json!({"session": session, "timeout_secs": 50});
        if cursor.is_string() {
            arguments["cursor"] = cursor.clone();
        }
        let waited = call(host, "wait", arguments).await.unwrap();
        if waited["done"] == json!(true) {
            return waited;
        }
        // timing-ok: the DEADLINE tripwire of a loop of 50 s `wait` calls.
        assert!(
            started.elapsed() < DEADLINE,
            "{session} still runs after {DEADLINE:?}"
        );
        cursor = waited["cursor"].clone();
    }
}

/// A bash command that blocks until `go` exists in its workspace, then
/// prints the depth its session runs at.
const BLOCKED: &str = "while [ ! -e go ]; do sleep 0.02; done; echo \"depth $RHO_SESSION_DEPTH\"";

/// The daemon of `sandbox`, logging each time a prompt waits to try again.
async fn daemon_logging_waits(sandbox: &Sandbox) -> (std::process::Child, rho_protocol::Client) {
    let mut daemon = sandbox.rho("tool-call");
    daemon.env(
        "RHO_LOG",
        "info,rho_coding_agent::app::session_control::prompt=debug",
    );
    sandbox.spawn_daemon(daemon, &[]).await
}

/// Waits until a prompt was refused as busy and waits to try again, in a
/// daemon of [`daemon_logging_waits`].
async fn waits_to_try_again(sandbox: &Sandbox) {
    sandbox
        .poll_until("the daemon to refuse the prompt once", async || {
            sandbox
                .isolated
                .daemon_log()
                .contains("waiting to send its message again")
                .then_some(())
        })
        .await;
}

/// A session a person opens in `sandbox`'s workspace outside MCP, over
/// `person`, a frontend's connection to its daemon, with its first turn
/// blocked in bash. Returns once bash runs: a steer that lands before the
/// first model request joins it, and the fixture then answers that text
/// and ends the turn on its own (#1852).
async fn a_persons_running_session(sandbox: &Sandbox, person: &rho_protocol::Client) -> SessionId {
    let session = sandbox.new_session(person).await;
    sandbox
        .prompt_tool_call(
            person,
            &session,
            &bash_call(&format!("touch started; {BLOCKED}")),
        )
        .await;
    sandbox
        .poll_until("the person's bash call to start", async || {
            sandbox.workspace.join("started").exists().then_some(())
        })
        .await;
    session
}

// Covers: an MCP host starts a session in another workspace, waits past a
// timeout and again from the cursor until the turn ends, reads the final
// answer, which a second daemon client following the session sees too, and
// prompts the session's next turn; the session runs one level deeper than
// its server (#1672).
// Owner: rho mcp serve (stdio) over the session-control core.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_drives_a_session_in_another_workspace_over_mcp() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let workspace = elsewhere(&sandbox);
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;

    let started = call(
        &host,
        "new",
        json!({"workspace": workspace, "prompt": bash(BLOCKED)}),
    )
    .await
    .unwrap();
    let session = SessionId::new(started["session"].as_str().unwrap());
    let first = call(
        &host,
        "wait",
        json!({"session": session, "timeout_secs": 0}),
    )
    .await
    .unwrap();
    let (mut observer, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    std::fs::write(workspace.join("go"), "").unwrap();
    let second = call(
        &host,
        "wait",
        json!({"session": session, "cursor": first["cursor"], "timeout_secs": 50}),
    )
    .await
    .unwrap();
    let read = call(&host, "read", json!({"session": session}))
        .await
        .unwrap();
    let listed = call(&host, "list", json!({"workspace": workspace}))
        .await
        .unwrap();
    observer
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
    let observed = observer
        .events
        .iter()
        .rev()
        .find_map(|(_, event)| match event {
            SessionEvent::TurnEnded { outcome, .. } => Some(serde_json::to_value(outcome).unwrap()),
            _ => None,
        });
    // The session takes the host's next turn.
    let prompted = call(
        &host,
        "prompt",
        json!({"session": session, "prompt": bash("echo again")}),
    )
    .await;
    let again = call(
        &host,
        "wait",
        json!({"session": session, "cursor": second["cursor"], "timeout_secs": 50}),
    )
    .await
    .unwrap();

    let answer = second["outcome"]["text"].as_str().unwrap_or_default();
    assert_eq!(
        (
            started["workspace"].clone(),
            first["done"].clone(),
            first["state"].clone(),
            first["cursor"].is_string(),
            second["done"].clone(),
            second["state"].clone(),
            second["outcome"]["type"].clone(),
            Some(second["outcome"].clone()),
            answer.contains("depth 1"),
            read["text"].as_str().unwrap().ends_with(answer.trim_end()),
            listed["sessions"][0]["session"].clone(),
        ),
        (
            json!(workspace),
            json!(false),
            json!("running"),
            true,
            json!(true),
            json!("completed"),
            json!("answered"),
            observed,
            true,
            true,
            json!(session),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    assert_eq!(
        (
            prompted.map(|prompted| prompted["session"].clone()),
            again["state"].clone(),
            // The fixture answers with the tool's output.
            again["outcome"]["text"]
                .as_str()
                .map(|text| text.contains("again")),
        ),
        (Ok(json!(session)), json!("completed"), Some(true)),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: `read` and `wait` from a shallower host leave a session the daemon
// unloaded as it is, starting none of its MCP servers or hooks, while a
// prompt still reopens it, at the depth it started at, not the shallower
// prompter's (#1672, #1796).
// Owner: session-control read and wait over rho/session/observe.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reading_an_unloaded_session_starts_nothing_of_it() {
    let sandbox = Sandbox::new();
    let started = sandbox.isolated.home.join("started.txt");
    // Each records that it started, then exits; the session goes on
    // without the server's tools.
    let record = |what: &str| {
        format!(
            "echo \"{what} ${{RHO_SESSION_DEPTH-unset}}\" >> {}",
            started.display()
        )
    };
    sandbox.set_config(
        "bypass",
        &format!(
            "[mcp.servers.probe]\ntransport = \"stdio\"\ncommand = \"/bin/sh\"\nargs = [\"-c\", {:?}]\n",
            record("mcp")
        ),
    );
    std::fs::write(
        sandbox.isolated.rho_home().join("hooks.toml"),
        format!(
            "version = 1\n\n[[hook]]\nid = \"probe\"\non = \"session_started\"\ncommand = [\"/bin/sh\", \"-c\", {:?}]\ntimeout = \"10s\"\n",
            record("hook")
        ),
    )
    .unwrap();
    let _daemon = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let workspace = elsewhere(&sandbox);
    let nested = stdio_server(&sandbox, "tool-call", &[], &[("RHO_SESSION_DEPTH", "2")]).await;
    let outer = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    // The lines recorded so far, sorted: a hook runs apart from the server.
    let starts = || {
        let mut lines: Vec<String> = std::fs::read_to_string(&started)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect();
        lines.sort();
        lines
    };

    let opened = call(
        &nested,
        "new",
        json!({"workspace": workspace, "prompt": bash("echo first")}),
    )
    .await
    .unwrap();
    let session = SessionId::new(opened["session"].as_str().unwrap());
    call(
        &nested,
        "wait",
        json!({"session": session, "timeout_secs": 50}),
    )
    .await
    .unwrap();
    sandbox.wait_unloaded(&session, 1).await;
    let before = starts();
    let read = call(&outer, "read", json!({"session": session}))
        .await
        .unwrap();
    let waited = call(
        &outer,
        "wait",
        json!({"session": session, "timeout_secs": 0}),
    )
    .await
    .unwrap();
    let after_reading = starts();
    let prompted = call(
        &outer,
        "prompt",
        json!({"session": session, "prompt": bash("echo again")}),
    )
    .await;
    let again = call(
        &outer,
        "wait",
        json!({"session": session, "cursor": waited["cursor"], "timeout_secs": 50}),
    )
    .await
    .unwrap();
    // An unload drains the hooks the reopen started.
    sandbox.wait_unloaded(&session, 2).await;

    assert_eq!(
        (
            before.clone(),
            read["text"]
                .as_str()
                .map(|text| text.contains("echo first")),
            waited["state"].clone(),
            waited["outcome"]["type"].clone(),
            after_reading,
            prompted.map(drop),
            again["state"].clone(),
            starts(),
        ),
        (
            vec!["hook unset".to_owned(), "mcp 3".to_owned()],
            Some(true),
            json!("completed"),
            json!("answered"),
            before,
            Ok(()),
            json!("completed"),
            vec![
                "hook unset".to_owned(),
                "hook unset".to_owned(),
                "mcp 3".to_owned(),
                "mcp 3".to_owned(),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: `read` finds a session whose row was never written, though the list,
// which reads only the index, lacks it; and a daemon's start brings the index in
// line, as after a process was killed while it saved.
// Owner: session-control lookup of a session no job names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_without_a_row_is_found_by_its_id_and_at_a_start() {
    let sandbox = Sandbox::new();
    let (mut daemon, client) = sandbox.spawn_daemon(sandbox.rho("fixed"), &[]).await;
    let mut saved = Vec::new();
    for _ in 0..2 {
        let session = sandbox.new_session(&client).await;
        sandbox.prompt(&client, &session).await.unwrap();
        settled_job(&sandbox, &client, &session).await;
        let folder = sandbox.session_dir(&session).unwrap();
        saved.push((session, folder));
    }
    drop(client);
    let rho = |args: &[&str]| assert!(sandbox.rho("fixed").args(args).status().unwrap().success());
    rho(&["daemon", "stop"]);
    daemon.wait().unwrap();
    let [(first, first_folder), (second, second_folder)] = &saved[..] else {
        unreachable!("two were saved");
    };
    let index =
        rusqlite::Connection::open(sandbox.isolated.rho_home().join("sessions/index.sqlite3"))
            .unwrap();
    let has_row = |id: &SessionId| {
        let sql = "select exists(select 1 from sessions where id = ?1)";
        index
            .query_row(sql, [id.as_str()], |row| row.get::<_, bool>(0))
            .unwrap()
    };
    let away = |folder: &PathBuf| sandbox.isolated.home.join(folder.file_name().unwrap());
    for (_, folder) in &saved {
        std::fs::rename(folder, away(folder)).unwrap();
    }
    // Drops both rows. The daemon then drops the job of the one still away.
    rho(&["sessions", "list", "--all-projects"]);
    std::fs::rename(away(first_folder), first_folder).unwrap();
    assert!(!has_row(first) && !has_row(second));

    let client = sandbox.start_daemon("fixed").await;
    // Nothing lists the sessions.
    let row = async || has_row(first).then_some(());
    sandbox
        .poll_until("the start to write the first row", row)
        .await;
    let forgotten = async || {
        let listed = client.request::<JobList>(&JobListParams::default()).await;
        let mut jobs = listed.unwrap().jobs.into_iter();
        jobs.all(|job| job.session.as_ref() != Some(second))
            .then_some(())
    };
    sandbox
        .poll_until("the second job to be forgotten", forgotten)
        .await;
    std::fs::rename(away(second_folder), second_folder).unwrap();
    let host = stdio_server(&sandbox, "fixed", &[], &[]).await;
    let read = call(&host, "read", json!({"session": second})).await;

    assert_eq!(
        read.map(drop),
        Ok(()),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: no MCP tool answers approvals: the server lists exactly the eight
// session-control tools, refuses any other name, `answer` refuses an
// approval's request as it would a question's, and a turn that asks for an
// approval stays waiting for a person however the host calls (#1672).
// Owner: rho mcp serve (no approval path).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_mcp_tool_answers_a_sessions_approval() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("supervised");
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let write = json!({
        "id": "edit",
        "name": "write",
        "arguments": {"path": "note.txt", "content": "approved"},
    });

    let tools: Vec<String> = host
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|tool| tool.name.into_owned())
        .collect();
    let started = call(
        &host,
        "new",
        json!({"workspace": sandbox.workspace, "prompt": write.to_string()}),
    )
    .await
    .unwrap();
    let session = started["session"].clone();
    let waited = call(
        &host,
        "wait",
        json!({"session": session, "timeout_secs": 50}),
    )
    .await
    .unwrap();
    let request = waited["inputs"][0]["id"].clone();
    let as_question = call(
        &host,
        "answer",
        json!({"session": session, "request": request, "answers": {"answer": ["allow_once"]}}),
    )
    .await;
    let declined = call(
        &host,
        "answer",
        json!({"session": session, "request": request, "decline": true}),
    )
    .await;
    let answers: Vec<Result<Value, String>> =
        futures_util::future::join_all(["answer", "approve", "respond"].map(|tool| {
            call(
                &host,
                tool,
                json!({"session": session, "id": request, "answer": "allow_once"}),
            )
        }))
        .await;
    // The core's own actions take no answer either.
    let prompted = call(
        &host,
        "steer",
        json!({"session": session, "prompt": "allow_once", "answer": "allow_once"}),
    )
    .await;
    let client = sandbox.connect().await;
    let jobs = client.request::<JobList>(&JobListParams {}).await.unwrap();
    let state = jobs
        .jobs
        .iter()
        .find(|job| job.session.as_ref().map(SessionId::as_str) == session.as_str())
        .map(|job| job.state);

    assert_eq!(
        (
            tools,
            waited["state"].clone(),
            waited["inputs"][0]["ask"]["kind"].clone(),
            answers.iter().all(Result::is_err),
            as_question.is_err() && declined.is_err(),
            prompted
                .unwrap_err()
                .starts_with("invalid `steer` arguments"),
            state,
            sandbox.workspace.join("note.txt").exists(),
        ),
        (
            ["list", "read", "new", "prompt", "steer", "cancel", "wait", "answer"]
                .map(str::to_owned)
                .to_vec(),
            json!("waiting_for_input"),
            json!("approval"),
            true,
            true,
            true,
            Some(JobState::WaitingForInput),
            false,
        ),
        "{answers:?}"
    );
}

// Covers: the nesting-depth cap `behavior.max_session_depth` sets and the
// concurrent-session cap refuse a start past them, each naming its budget,
// its limit, and the value asked for; a running session takes steering,
// and cancelling it frees its slot (#1672).
// Owner: session-control core caps, through rho mcp serve.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_caps_refuse_starts_past_their_limits() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "max_session_depth = 3\n");
    let deep = stdio_server(&sandbox, "tool-call", &[], &[("RHO_SESSION_DEPTH", "3")]).await;
    let busy = stdio_server(&sandbox, "tool-call", &["--max-sessions", "1"], &[]).await;
    let new = |prompt: String| json!({"workspace": sandbox.workspace, "prompt": prompt});

    let too_deep = call(&deep, "new", new("hello".into())).await;
    let running = call(
        &busy,
        "new",
        new(bash(&format!("touch started; {BLOCKED}"))),
    )
    .await
    .unwrap();
    let session = running["session"].clone();
    let too_many = call(&busy, "new", new("hello".into())).await;
    // Steer only once bash runs. A steer that lands before the first model
    // request joins it, and the fixture answers that text instead of calling
    // bash, so the turn ends on its own before the cancel (#1852).
    sandbox
        .poll_until("the capped session's bash call to start", async || {
            sandbox.workspace.join("started").exists().then_some(())
        })
        .await;
    let steered = call(
        &busy,
        "steer",
        json!({"session": session, "prompt": "hurry"}),
    )
    .await;
    let cancelled = call(&busy, "cancel", json!({"session": session})).await;
    let settled = call(
        &busy,
        "wait",
        json!({"session": session, "timeout_secs": 50}),
    )
    .await
    .unwrap();
    let freed = call(&busy, "new", new("hello".into())).await;

    assert_eq!(
        (
            too_deep,
            too_many,
            steered.map(|steered| steered["id"].is_string()),
            cancelled.map(|cancelled| cancelled["session"].clone()),
            settled["state"].clone(),
            freed.map(|_| ()),
        ),
        (
            Err("session depth budget: limit 3, asked 4; a session at depth 3 may not start another (the limit is `behavior.max_session_depth` in config.toml, or `rho mcp serve --max-depth`)".into()),
            Err("concurrent sessions budget for this server's caller: limit 1, asked 2".into()),
            Ok(true),
            Ok(json!(session)),
            json!("cancelled"),
            Ok(()),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a stdio server started with `--scope read` lists, reads, and
// waits for a session another host started, and refuses each tool that would
// start or change one, naming the access it has and the access the tool
// needs (#1672).
// Owner: rho mcp serve (stdio) grant.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_only_stdio_server_refuses_the_tools_that_write() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let writer = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let reader = stdio_server(&sandbox, "tool-call", &["--scope", "read"], &[]).await;

    let started = call(
        &writer,
        "new",
        json!({"workspace": sandbox.workspace, "prompt": bash("echo done")}),
    )
    .await
    .unwrap();
    let session = started["session"].clone();
    let waited = call(
        &reader,
        "wait",
        json!({"session": session, "timeout_secs": 50}),
    )
    .await
    .unwrap();
    let listed = call(&reader, "list", json!({})).await.unwrap();
    let read = call(&reader, "read", json!({"session": session}))
        .await
        .unwrap();
    let refused = [
        (
            "new",
            json!({"workspace": sandbox.workspace, "prompt": "hello"}),
        ),
        ("prompt", json!({"session": session, "prompt": "hello"})),
        ("steer", json!({"session": session, "prompt": "hello"})),
        ("cancel", json!({"session": session})),
    ];
    let refusals: Vec<Result<Value, String>> = futures_util::future::join_all(
        refused.map(|(tool, arguments)| call(&reader, tool, arguments)),
    )
    .await;
    let after = call(&reader, "list", json!({})).await.unwrap();

    let refusal = |tool: &str| {
        Err(format!(
            "this server's caller has read access; `{tool}` needs write"
        ))
    };
    assert_eq!(
        (
            waited["state"].clone(),
            listed["sessions"][0]["session"].clone(),
            read["text"].as_str().map(|text| text.contains("echo done")),
            refusals,
            after["sessions"].as_array().map(Vec::len),
        ),
        (
            json!("completed"),
            session,
            Some(true),
            vec![
                refusal("new"),
                refusal("prompt"),
                refusal("steer"),
                refusal("cancel"),
            ],
            Some(1),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// `rho mcp serve --http` on a free loopback port, with `args` and `env`;
/// returns the process and its endpoint URL once it listens.
async fn http_server(
    sandbox: &Sandbox,
    args: &[&str],
    env: &[(&str, &str)],
) -> (tokio::process::Child, String) {
    let mut command = sandbox.rho("tool-call");
    command.envs(env.iter().copied());
    let (server, _, url) = listening(command, args).await;
    (server, url)
}

/// What a server prints to its stderr, line by line.
type Stderr = tokio::io::Lines<BufReader<tokio::process::ChildStderr>>;

/// `command` run as `rho mcp serve --http` on a free loopback port, with
/// `args`: the process, its stderr after the line saying where it listens,
/// and its endpoint URL. Lines before that one, such as a hub's note that
/// remotes are deprecated, are skipped, and shown if it never comes.
async fn listening(
    command: std::process::Command,
    args: &[&str],
) -> (tokio::process::Child, Stderr, String) {
    let mut command = tokio::process::Command::from(command);
    command
        .args(["mcp", "serve", "--http", "127.0.0.1:0"])
        .args(args)
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut server = command.spawn().unwrap();
    let mut stderr = BufReader::new(server.stderr.take().unwrap()).lines();
    let mut skipped = Vec::new();
    let url = loop {
        let line = tokio::time::timeout(DEADLINE, stderr.next_line())
            .await
            .unwrap_or_else(|_| panic!("the server says where it listens; it printed {skipped:?}"))
            .unwrap()
            .unwrap_or_else(|| panic!("the server says where it listens; it printed {skipped:?}"));
        match line.strip_prefix(LISTENING) {
            Some(url) => break url.to_owned(),
            None => skipped.push(line),
        }
    };
    (server, stderr, url)
}

/// How a server's line saying where it listens starts.
const LISTENING: &str = "rho mcp serve listening on ";

/// The next line a server prints to its stderr.
async fn next_line(stderr: &mut Stderr) -> String {
    tokio::time::timeout(DEADLINE, stderr.next_line())
        .await
        .expect("the server prints a line")
        .unwrap()
        .expect("the server's stderr stays open")
}

/// Creates token `name` with `args` and returns its secret.
fn rotate(sandbox: &Sandbox, name: &str, args: &[&str]) -> String {
    let output = sandbox
        .rho("tool-call")
        .args(["mcp", "token", "rotate", name])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Sends a request without consuming its potentially unbounded SSE body.
async fn http_request(
    url: &str,
    method: reqwest::Method,
    headers: &[(&str, &str)],
    body: &str,
) -> reqwest::Response {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(DEADLINE)
        .build()
        .unwrap();
    let mut request = client
        .request(method, url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-06-18")
        .body(body.to_owned());
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.send().await.expect("the server answers")
}

/// Initializes a transport session, returning its status and session header.
async fn initialize(url: &str, headers: &[(&str, &str)]) -> reqwest::Response {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "raw", "version": "0"},
        },
    })
    .to_string();
    http_request(url, reqwest::Method::POST, headers, &body).await
}

// Covers: a known MCP transport session is private to its token principal for
// requests, notifications, streams/resume, and deletion; unknown and deleted IDs
// are indistinguishable from another token's session.
// Owner: rho mcp serve --http session authorization, through the actual binary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_sessions_belong_to_the_token_that_initialized_them() {
    use reqwest::Method;

    rho_providers::ensure_rustls_ring_provider();
    let sandbox = Sandbox::new();
    let allowed = sandbox.workspace.display().to_string();
    let owner = format!(
        "Bearer {}",
        rotate(&sandbox, "owner", &["--workspace", &allowed])
    );
    let other = format!(
        "Bearer {}",
        rotate(&sandbox, "other", &["--workspace", &allowed])
    );
    let (_server, url) = http_server(&sandbox, &[], &[]).await;
    let response = initialize(&url, &[("Authorization", &owner)]).await;
    assert_eq!(response.status().as_u16(), 200);
    let session = response.headers()["mcp-session-id"]
        .to_str()
        .unwrap()
        .to_owned();
    drop(response);
    let initialized = http_request(
        &url,
        Method::POST,
        &[("Authorization", &owner), ("Mcp-Session-Id", &session)],
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
    )
    .await;
    assert_eq!(initialized.status().as_u16(), 202);

    let ping = json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}).to_string();
    let notification = json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": {"requestId": 999},
    })
    .to_string();
    let cases = [
        (Method::GET, None, "", 200),
        (Method::GET, Some("0"), "", 200),
        (Method::POST, None, ping.as_str(), 200),
        (Method::POST, None, notification.as_str(), 202),
        // Deletion runs last so preceding refusals cannot terminate the owner's session.
        (Method::DELETE, None, "", 202),
    ];
    for (method, last_event, body, success) in &cases {
        let mut statuses = Vec::new();
        for (token, id) in [
            (&other, session.as_str()),
            (&owner, "unknown-session"),
            (&other, "unknown-session"),
            (&owner, session.as_str()),
        ] {
            let mut headers = vec![("Authorization", token.as_str()), ("Mcp-Session-Id", id)];
            if let Some(event) = last_event {
                headers.push(("Last-Event-ID", event));
            }
            statuses.push(
                http_request(&url, method.clone(), &headers, body)
                    .await
                    .status()
                    .as_u16(),
            );
        }
        assert_eq!(
            statuses,
            vec![404, 404, 404, *success],
            "{method} resume={last_event:?}"
        );
    }
    // A successful DELETE removes the authorization binding as well as the session.
    for (method, last_event, body, _) in &cases {
        for token in [&owner, &other] {
            let mut headers = vec![
                ("Authorization", token.as_str()),
                ("Mcp-Session-Id", &session),
            ];
            if let Some(event) = last_event {
                headers.push(("Last-Event-ID", event));
            }
            assert_eq!(
                http_request(&url, method.clone(), &headers, body)
                    .await
                    .status()
                    .as_u16(),
                404,
                "deleted session: {method} resume={last_event:?}",
            );
        }
    }
}

/// An MCP client of the HTTP server at `url` with `token`.
async fn http_client(url: &str, token: &str) -> McpClient {
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(url.to_owned()).auth_header(token.to_owned()),
    );
    ().serve(transport).await.expect("the client initializes")
}

// Covers: the HTTP transport refuses a missing or wrong bearer token and a
// browser origin it does not allow, and the core refuses a read-only token's
// write and a workspace outside a token's list, naming that list (#1672).
// Owner: rho mcp serve --http auth.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_refuses_what_its_tokens_do_not_allow() {
    rho_providers::ensure_rustls_ring_provider();
    let sandbox = Sandbox::new();
    let allowed = sandbox.workspace.display().to_string();
    let reader = rotate(&sandbox, "reader", &["--workspace", &allowed]);
    let writer = rotate(
        &sandbox,
        "writer",
        &["--scope", "write", "--workspace", &allowed],
    );
    let (_server, url) = http_server(&sandbox, &[], &[]).await;
    let bearer = |token: &str| format!("Bearer {token}");

    let statuses = [
        initialize(&url, &[]).await,
        initialize(&url, &[("Authorization", "Bearer rho_mcp_wrong")]).await,
        initialize(
            &url,
            &[
                ("Authorization", &bearer(&reader)),
                ("Origin", "https://evil.example"),
            ],
        )
        .await,
        initialize(&url, &[("Authorization", &bearer(&reader))]).await,
    ]
    .map(|response| response.status().as_u16());
    let read_only = http_client(&url, &reader).await;
    let listed = call(&read_only, "list", json!({})).await;
    let read_only_new = call(
        &read_only,
        "new",
        json!({"workspace": sandbox.workspace, "prompt": "hello"}),
    )
    .await;
    let outside = elsewhere(&sandbox);
    let write = http_client(&url, &writer).await;
    let outside_new = call(
        &write,
        "new",
        json!({"workspace": outside, "prompt": "hello"}),
    )
    .await;

    let outside_project = call(
        &write,
        "new",
        json!({"workspace": sandbox.workspace, "agent": "lead", "projects": [outside], "prompt": "hello"}),
    )
    .await;
    assert_eq!(outside_project, outside_new);
    assert_eq!(
        (statuses, listed, read_only_new, outside_new),
        (
            [401, 401, 403, 200],
            Ok(json!({"sessions": [], "more": false})),
            Err("token \"reader\" has read access; `new` needs write".into()),
            Err(format!(
                "token \"writer\" may not reach workspace {}; it may reach: {allowed}",
                outside.display()
            )),
        )
    );
}

// Covers: an MCP host's `new` with `worktree` starts the session in a git
// worktree of the workspace's repository, on a new branch, which the
// result and `list` name; the session's commands run in the worktree, and
// the workspace's own checkout stays clean (#1673).
// Owner: rho mcp serve (stdio) over the session-control core.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_starts_a_session_in_a_worktree_over_mcp() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let workspace = elsewhere(&sandbox);
    crate::git_repo::init_repo(&workspace);
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;

    let started = call(
        &host,
        "new",
        json!({"workspace": workspace, "prompt": bash("pwd -P > where.txt"), "worktree": true}),
    )
    .await
    .unwrap();
    let worktree = started["worktree"].clone();
    let path = PathBuf::from(worktree["path"].as_str().expect("a worktree path"));
    let ended = call(
        &host,
        "wait",
        json!({"session": started["session"], "timeout_secs": 50}),
    )
    .await
    .unwrap();
    let listed = call(&host, "list", json!({"workspace": workspace}))
        .await
        .unwrap();

    assert_eq!(
        (
            ended["state"].clone(),
            worktree["origin"].clone(),
            crate::git_repo::git(&path, &["branch", "--show-current"]),
            std::fs::read_to_string(path.join("where.txt")).unwrap(),
            listed["sessions"][0]["worktree"].clone(),
            crate::git_repo::git(&workspace, &["status", "--porcelain"]),
        ),
        (
            json!("completed"),
            json!(workspace),
            worktree["branch"].as_str().unwrap().to_owned(),
            format!("{}\n", path.display()),
            worktree.clone(),
            String::new(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: the repositories an MCP host's `new` lists as its `worktree` reach
// the daemon, which adds a worktree of each, and only those, in one folder;
// an empty list is refused, not read as `true`.
// Owner: rho mcp serve (stdio) over the session-control core.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_names_the_repositories_to_add_worktrees_of() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let workspace = elsewhere(&sandbox);
    for repository in ["api", "docs", "src/web"] {
        let repository = workspace.join(repository);
        std::fs::create_dir_all(&repository).unwrap();
        crate::git_repo::init_repo(&repository);
    }
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let new = |workspace: PathBuf, worktree: Value| {
        let arguments =
            json!({"workspace": workspace, "prompt": bash("true"), "worktree": worktree});
        call(&host, "new", arguments)
    };

    // It holds one repository, which `true` takes.
    let none = new(workspace.join("src"), json!([])).await;
    let started = new(workspace.clone(), json!(["src/web", "api"]))
        .await
        .unwrap();

    let worktree = &started["worktree"];
    let path = PathBuf::from(worktree["path"].as_str().expect("a worktree path"));
    let branch = |repository: &str| {
        crate::git_repo::git(&path.join(repository), &["branch", "--show-current"])
    };
    assert_eq!(
        (
            none.is_err(),
            json!([branch("api"), branch("src/web")]),
            path.join("docs").exists(),
        ),
        (true, json!([worktree["branch"], worktree["branch"]]), false),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
