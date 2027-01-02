//! A daemon session's MCP servers after `config.toml` changed, through the
//! real binary: reloaded in place, from a client
//! (`rho/session/mcp/reload`) and from the agent's `mcp_reload` tool, those
//! of the agents the session starts, and those of a saved session reopened.

use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        JobList, McpSecretSet, SessionAnswer, SessionCancel, SessionMcp, SessionMcpReload,
        SessionMcpReload, SessionObserve,
    },
    Ask, Client, DaemonNotification, ErrorCode, InputAnswer, JobKind, JobListParams, JobState,
    McpSecretKind, McpSecretSetParams, McpSecretSlot, McpServer, SecretAsks, SecretValue,
    SessionAnswerParams, SessionCancelParams, SessionEvent, SessionEventParams, SessionId,
    SessionMcpParams, SessionMcpReloadOutcome, SessionMcpReloadParams, SessionMcpStatus,
    SessionObserveParams, SessionSecretAsk, SessionSetup, TurnOutcome,
};
use serde_json::json;

use super::{
    sessions::{
        delegate_and_deliver, files_holding, follow_up, settled, settled_job, through_codemode,
        Sandbox, DEADLINE, UNLOAD_SOON, WORKFLOW_AGENT,
    },
    setup::turn,
};

/// A stdio MCP server serving one tool, `search`, which answers `found`,
/// that appends the `TOKEN` it started with to the log beside it.
pub(super) struct Probe {
    server: PathBuf,
    log: PathBuf,
}

impl Probe {
    pub(super) fn new(sandbox: &Sandbox) -> Self {
        let root = sandbox.workspace.parent().unwrap();
        let probe = Self {
            server: root.join("server.py"),
            log: root.join("mcp.txt"),
        };
        std::fs::write(
            &probe.server,
            r#"import json, os, sys
with open(sys.argv[1], "a") as f:
    f.write(os.environ.get("TOKEN", "unset") + "\n")
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    method = message.get("method")
    if method == "initialize":
        result = {"protocolVersion": message["params"]["protocolVersion"],
                  "capabilities": {"tools": {}},
                  "serverInfo": {"name": "probe", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "search", "inputSchema": {"type": "object"}}]}
    elif method == "tools/call":
        result = {"content": [{"type": "text", "text": "found"}]}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#,
        )
        .unwrap();
        probe
    }

    /// The same server at another place: it logs to `log`, beside this one's.
    fn moved(&self, log: &str) -> Self {
        Self {
            server: self.server.clone(),
            log: self.log.with_file_name(log),
        }
    }

    /// Its `[mcp.servers.probe]` table, with `extra` lines.
    fn table(&self, extra: &str) -> String {
        self.named("probe", extra)
    }

    /// Its `[mcp.servers.probe]` table, as a server that starts only once
    /// `go` exists.
    pub(super) fn held(&self, go: &Path) -> String {
        let script = format!(
            "while [ ! -e {go:?} ]; do sleep 0.02; done; exec python3 {:?} {:?}",
            self.server, self.log
        );
        format!(
            "[mcp.servers.probe]\ntransport = \"stdio\"\ncommand = \"sh\"\nargs = [\"-c\", {script:?}]\n"
        )
    }

    /// Its table as the server `identity`, with `extra` lines.
    pub(super) fn named(&self, identity: &str, extra: &str) -> String {
        format!(
            "[mcp.servers.{identity}]\ntransport = \"stdio\"\ncommand = \"python3\"\nargs = [{:?}, {:?}]\n{extra}\n",
            path(&self.server),
            path(&self.log),
        )
    }

    /// The tokens it started with, one line each.
    fn starts(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

fn path(path: &Path) -> String {
    path.display().to_string()
}

/// Runs `call` as the session's next turn and waits for it to settle.
/// Prompts wait for the session's servers, so they have settled by then.
pub(super) async fn run(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    call: serde_json::Value,
) {
    sandbox.prompt_tool_call(client, session, &call).await;
    settled_job(sandbox, client, session).await;
}

pub(super) fn bash_true() -> serde_json::Value {
    json!({"id": "bash", "name": "bash", "arguments": {"command": "true"}})
}

// Covers: a running daemon session's MCP server that waited for its stored
// secret starts with it on `rho/session/mcp/reload`, and its tools join the
// session, without opening the session again; a reload before the secret is
// stored answers with the server still naming the secret it waits for.
// Owner: daemon session MCP reload.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_starts_the_server_whose_secret_was_stored() {
    let sandbox = Sandbox::new();
    let probe = Probe::new(&sandbox);
    sandbox.set_config("bypass", &probe.table("env_from_secret = [\"TOKEN\"]"));
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    run(&sandbox, &client, &session, bash_true()).await;
    let waiting = client
        .request::<SessionMcpReload>(&SessionMcpReloadParams::new(session.clone()))
        .await
        .unwrap();

    client
        .request::<McpSecretSet>(&McpSecretSetParams::new("probe", "TOKEN", "token-reload"))
        .await
        .unwrap();
    let reloaded = client
        .request::<SessionMcpReload>(&SessionMcpReloadParams::new(session))
        .await
        .unwrap();

    assert_eq!(
        (
            waiting
                .inventory
                .servers
                .iter()
                .map(|row| (row.status, row.missing_secrets.as_slice()))
                .collect::<Vec<_>>(),
            reloaded.outcome,
            reloaded
                .inventory
                .servers
                .iter()
                .map(|server| (server.identity.as_str(), server.status, server.tool_count))
                .collect::<Vec<_>>(),
            probe.starts(),
        ),
        (
            vec![(
                SessionMcpStatus::NeedsSecret,
                &[McpSecretSlot::new(McpSecretKind::Env, "TOKEN")][..],
            )],
            SessionMcpReloadOutcome::Reloaded {
                kept: Vec::new(),
                started: vec!["probe".to_owned()],
                stopped: Vec::new(),
            },
            vec![("probe", SessionMcpStatus::Connected, 1)],
            "token-reload\n".to_owned(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a server the agent added to config mid-session starts when the
// agent calls `mcp_reload`, and once the turn ends the session lists it
// with its tools, without a client reloading or reopening the session.
// Owner: `mcp_reload` tool through a daemon session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_mcp_reload_tool_starts_a_server_added_mid_session() {
    let sandbox = Sandbox::new();
    let probe = Probe::new(&sandbox);
    sandbox.set_config("bypass", "");
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    run(&sandbox, &client, &session, bash_true()).await;

    sandbox.set_config("bypass", &probe.table(""));
    // Not declared: an agent calls it through `codemode`.
    let reload = through_codemode("reload", "mcp_reload", json!({}));
    run(&sandbox, &client, &session, reload).await;
    let inventory = client
        .request::<SessionMcp>(&SessionMcpParams { session })
        .await
        .unwrap();

    assert_eq!(
        (
            inventory
                .servers
                .iter()
                .map(|server| (server.identity.as_str(), server.status, server.tool_count))
                .collect::<Vec<_>>(),
            probe.starts(),
        ),
        (
            vec![("probe", SessionMcpStatus::Connected, 1)],
            "unset\n".to_owned(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: an agent configuring a server gets its secret from the person
// with `request_secret` and stores it by piping the variable to
// `rho mcp secret set`, so a reload starts the server with it; and the
// value lands nowhere else the daemon writes: not the transcript, the tool
// result, nor the log.
// Owner: daemon secret asks -> MCP stored secrets.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_the_agent_asks_for_is_stored_for_its_server_alone() {
    const VALUE: &str = "tok-asked-7f3e";
    let sandbox = Sandbox::new();
    let probe = Probe::new(&sandbox);
    sandbox.set_config("bypass", &probe.table("env_from_secret = [\"TOKEN\"]"));
    let client = sandbox.start_daemon("tool-call").await;
    let rho = env!("CARGO_BIN_EXE_rho");
    let script = format!(
        r#"asked = call_tool("request_secret", {{"name": "TOKEN", "reason": "the probe reads it"}})
if asked["is_error"]:
    fail(asked["content"])
stored = call_tool("bash", {{"command": "printf %s \"$TOKEN\" | '{rho}' mcp secret set probe TOKEN"}})
if stored["is_error"]:
    fail(stored["content"])"#
    );
    let ask = json!({"id": "ask", "name": "codemode", "arguments": {"script": script}});

    let session = sandbox
        .new_session_with_setup(
            &client,
            SessionSetup {
                session_secret_asks: SecretAsks::Shown,
                ..SessionSetup::default()
            },
        )
        .await;
    sandbox.prompt_tool_call(&client, &session, &ask).await;
    let request = sandbox
        .poll_until("the turn to ask for the secret", async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap();
            let job = jobs.jobs.into_iter().find(|job| {
                job.session.as_ref() == Some(&session) && job.state == JobState::WaitingForInput
            })?;
            job.live?.inputs.into_iter().next()
        })
        .await;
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
    let job = settled_job(&sandbox, &client, &session).await;
    let reloaded = client
        .request::<SessionMcpReload>(&SessionMcpReloadParams::new(session))
        .await
        .unwrap();

    let root = sandbox.workspace.parent().unwrap();
    assert_eq!(
        (
            job.state,
            request.ask,
            reloaded.outcome,
            probe.starts(),
            files_holding(root, VALUE),
        ),
        (
            JobState::Completed,
            Ask::SessionSecret(SessionSecretAsk::new(
                "TOKEN",
                Some("the probe reads it".into())
            )),
            SessionMcpReloadOutcome::Reloaded {
                kept: Vec::new(),
                started: vec!["probe".to_owned()],
                stopped: Vec::new(),
            },
            format!("{VALUE}\n"),
            // The daemon's credential store, and what the probe logged.
            vec![
                "home/.rho/credentials/secrets.json".to_owned(),
                "mcp.txt".to_owned(),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Holds a turn's shell command until the test opens it.
struct Gate {
    /// Made by the command as it reaches the gate.
    reached: PathBuf,
    /// The named pipe the command reads a line from.
    pipe: PathBuf,
    /// Its other end, open for both so that opening it never blocks.
    opener: std::fs::File,
}

impl Gate {
    fn new(sandbox: &Sandbox) -> Self {
        let root = sandbox.workspace.parent().unwrap();
        let pipe = root.join("gate");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success(), "mkfifo makes the gate");
        Self {
            reached: root.join("reached"),
            opener: std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&pipe)
                .unwrap(),
            pipe,
        }
    }

    /// The call that waits at the gate.
    fn call(&self) -> serde_json::Value {
        let command = format!(
            "touch {:?} && read -r _ < {:?}",
            path(&self.reached),
            path(&self.pipe)
        );
        json!({"id": "gate", "name": "bash", "arguments": {"command": command}})
    }

    /// Returns once the call waits at the gate.
    async fn reached(&self, sandbox: &Sandbox) {
        sandbox
            .poll_until("a call to reach the gate", async || {
                self.reached.exists().then_some(())
            })
            .await;
    }

    fn open(&self) {
        use std::io::Write;

        (&self.opener).write_all(b"\n").unwrap();
    }
}

/// Points the config's server `probe` at `to` and stores `token` for it, as
/// a person moving the server does.
async fn move_probe(sandbox: &Sandbox, client: &Client, to: &Probe, token: &str) {
    sandbox.set_config("bypass", &to.table("env_from_secret = [\"TOKEN\"]"));
    client
        .request::<McpSecretSet>(&McpSecretSetParams::new("probe", "TOKEN", token))
        .await
        .unwrap();
}

/// A new session that started the config's server at `probe`, with `setup`.
async fn session_running(
    sandbox: &Sandbox,
    client: &Client,
    probe: &Probe,
    setup: SessionSetup,
) -> SessionId {
    let session = sandbox.new_session_with_setup(client, setup).await;
    // Opening does not wait for the server.
    sandbox
        .poll_until("the session's server to start", async || {
            (!probe.starts().is_empty()).then_some(())
        })
        .await;
    session
}

// Covers: a subagent, and a follow-up of it, start the MCP servers config
// names when each starts, not those it named when their parent opened, so a
// secret stored for a server that moved never reaches the place it left.
// Owner: subagent launch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_and_its_follow_up_start_the_servers_config_names_then() {
    let sandbox = Sandbox::new();
    let first = Probe::new(&sandbox);
    let (second, third) = (first.moved("second.txt"), first.moved("third.txt"));
    let client = sandbox.start_daemon("tool-call").await;
    move_probe(&sandbox, &client, &first, "token-1").await;
    let session = session_running(&sandbox, &client, &first, SessionSetup::default()).await;

    move_probe(&sandbox, &client, &second, "token-2").await;
    let (_, run) = delegate_and_deliver(&sandbox, &client, &session, "worker").await;
    move_probe(&sandbox, &client, &third, "token-3").await;
    let followed = follow_up(&sandbox, &client, &session, &run, &bash_true()).await;

    assert_eq!(
        (
            (run.state, followed.state),
            [first.starts(), second.starts(), third.starts()],
        ),
        (
            (JobState::Completed, JobState::Completed),
            ["token-1\n", "token-2\n", "token-3\n"].map(str::to_owned),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: `/agent:<name>` starts the MCP servers config names when the
// command runs, not those it named when the session opened. Starting them
// within the turn once overflowed the daemon's worker stack, which stopped
// the daemon.
// Owner: daemon session commands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_command_starts_the_servers_config_names_then() {
    let sandbox = Sandbox::new();
    let first = Probe::new(&sandbox);
    let second = first.moved("second.txt");
    let client = sandbox.start_daemon("tool-call").await;
    move_probe(&sandbox, &client, &first, "token-1").await;
    let session = session_running(&sandbox, &client, &first, SessionSetup::default()).await;

    move_probe(&sandbox, &client, &second, "token-2").await;
    let command = format!("/agent:worker {}", bash_true());
    let (outcome, _) = turn(&sandbox, &client, &session, &command).await;

    assert!(
        matches!(outcome, TurnOutcome::Answered { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        [first.starts(), second.starts()],
        ["token-1\n", "token-2\n"].map(str::to_owned),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a cancel, or the daemon's stop, that arrives while `/agent:<name>`
// waits for the agent's servers leaves the prompt unsaved once they started.
// Owner: daemon session commands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_command_ended_while_its_servers_start_is_not_saved() {
    const TASK: &str = "look at the parser";
    for (stops, refusal) in [
        (false, ErrorCode::TurnEnded),
        (true, ErrorCode::DaemonStopping),
    ] {
        let sandbox = Sandbox::new();
        let probe = Probe::new(&sandbox);
        let root = sandbox.workspace.parent().unwrap();
        let (reached, go) = (root.join("reached"), root.join("go"));
        let client = sandbox.start_daemon("fixed").await;
        let session = sandbox.new_session(&client).await;
        let held = format!(
            "touch {reached:?}; while [ ! -e {go:?} ]; do sleep 0.02; done; \
             exec python3 {:?} {:?}",
            probe.server, probe.log
        );
        sandbox.set_config(
            "bypass",
            &format!(
                "[mcp.servers.probe]\ntransport = \"stdio\"\ncommand = \"sh\"\nargs = [\"-c\", {held:?}]\n"
            ),
        );

        let command = format!("/agent:worker {TASK}");
        let prompt = sandbox.prompt_text(&client, &session, &command);
        let end = async {
            sandbox
                .poll_until("the agent's server to start", async || {
                    reached.exists().then_some(())
                })
                .await;
            if stops {
                let stop = sandbox.rho("fixed").args(["daemon", "stop"]).spawn();
                return Some(stop.unwrap());
            }
            client
                .request::<SessionCancel>(&SessionCancelParams::new(session.clone()))
                .await
                .unwrap();
            std::fs::write(&go, "").unwrap();
            None
        };
        let (refused, stop) = tokio::join!(prompt, end);
        std::fs::write(&go, "").unwrap();
        if let Some(mut stop) = stop {
            assert!(stop.wait().unwrap().success());
        }

        let saved = sandbox.session_dir(&session).is_some_and(|dir| {
            std::fs::read_to_string(dir.join("session.jsonl"))
                .unwrap()
                .contains(TASK)
        });
        assert_eq!(
            (refused, saved),
            (Err(Some(refusal)), false),
            "log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

// Covers: a workflow run's agent node starts the MCP servers config names
// when the node starts, not those it named when the run did.
// Owner: workflow agent node launch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_node_starts_the_servers_config_names_then() {
    let sandbox = Sandbox::new();
    let first = Probe::new(&sandbox);
    let second = first.moved("second.txt");
    let gate = Gate::new(&sandbox);
    let workflows = sandbox.workspace.join("wf");
    std::fs::create_dir_all(workflows.join("agents")).unwrap();
    std::fs::write(workflows.join("agents/fixture.md"), WORKFLOW_AGENT).unwrap();
    let node = |name: &str, after: &str, call: serde_json::Value| {
        format!(
            "agent(name = {name:?}, agent = \"fixture\", prompt = {:?}, needs = [{after}], \
             access = \"mutating\", timeout_seconds = 600, max_output_bytes = 100000),",
            call.to_string()
        )
    };
    std::fs::write(
        workflows.join("main.star"),
        format!(
            "def build(inputs):\n    return workflow(name = \"moved\", nodes = [{} {}])\n\n\
             WORKFLOW = define(inputs = {{}}, build = build)\n",
            node("waits", "", gate.call()),
            node("after", "\"waits\"", bash_true()),
        ),
    )
    .unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    move_probe(&sandbox, &client, &first, "token-1").await;
    let session = session_running(&sandbox, &client, &first, SessionSetup::default()).await;
    let start = through_codemode(
        "start",
        "workflow",
        json!({"action": "start", "file": "wf/main.star"}),
    );
    // The turn that started the run may wait for its result.
    sandbox.prompt_tool_call(&client, &session, &start).await;

    // The first node, which started the server where it was, holds the run
    // until the server moved.
    gate.reached(&sandbox).await;
    move_probe(&sandbox, &client, &second, "token-2").await;
    gate.open();
    let workflow = settled(&sandbox, &client, |job| job.kind == JobKind::Workflow).await;

    assert_eq!(
        (workflow.state, [first.starts(), second.starts()]),
        (
            JobState::Completed,
            // The session's start, then the first node's.
            ["token-1\ntoken-1\n", "token-2\n"].map(str::to_owned),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// A session whose `config.toml` stopped loading since it opened.
struct BrokenConfig {
    session: SessionId,
    /// The server its client passed in, which logged `token-host` once.
    hosted: Probe,
    /// The server config named, which logged `token-1` once.
    configured: Probe,
}

impl BrokenConfig {
    async fn open(sandbox: &Sandbox, client: &Client) -> Self {
        let configured = Probe::new(sandbox);
        let hosted = configured.moved("hosted.txt");
        move_probe(sandbox, client, &configured, "token-1").await;
        let setup = SessionSetup {
            mcp_servers: vec![McpServer::Stdio {
                name: "hosted".into(),
                command: "python3".into(),
                args: vec![path(&hosted.server), path(&hosted.log)],
                env: [("TOKEN".to_owned(), "token-host".to_owned())]
                    .into_iter()
                    .collect(),
            }],
            ..SessionSetup::default()
        };
        let session = session_running(sandbox, client, &configured, setup).await;
        sandbox
            .poll_until("the client's server to start", async || {
                (!hosted.starts().is_empty()).then_some(())
            })
            .await;
        // As saved halfway through an edit of a literal secret.
        sandbox.set_config(
            "bypass",
            "[mcp.servers.probe.env]\nTOKEN = \"token-half-typed",
        );
        Self {
            session,
            hosted,
            configured,
        }
    }

    /// What the client's server and config's logged.
    fn starts(&self) -> [String; 2] {
        [self.hosted.starts(), self.configured.starts()]
    }
}

/// Whether `event` is a notice that names the config file, which must not
/// quote the secret on the line that does not parse.
fn names_the_config(sandbox: &Sandbox, event: &SessionEvent) -> bool {
    let config = path(&sandbox.shown_config_path());
    let SessionEvent::Notice { text } = event else {
        return false;
    };
    assert!(!text.contains("token-half-typed"), "{text}");
    text.contains(&config)
}

// Covers: a subagent started while config does not load starts none of its
// servers, rather than the ones it named earlier, and its transcript says
// so; it still gets the server its parent's client passed in.
// Owner: subagent launch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_starts_no_configured_server_while_config_does_not_load() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let broken = BrokenConfig::open(&sandbox, &client).await;
    let gate = Gate::new(&sandbox);
    let delegate = json!({"id": "delegate", "name": "agent",
        "arguments": {"agent_id": "worker", "prompt": gate.call().to_string()}});
    sandbox
        .prompt_tool_call(&client, &broken.session, &delegate)
        .await;

    // Held in its turn, so its transcript is still the live one.
    gate.reached(&sandbox).await;
    let jobs = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap();
    let child = jobs
        .jobs
        .into_iter()
        .find(|job| job.kind == JobKind::Subagent)
        .and_then(|job| job.session)
        .expect("the subagent runs in a session");
    let (observer, mut notifications) = sandbox.connect_following().await;
    observer
        .request::<SessionObserve>(&SessionObserveParams {
            session: child.clone(),
            after: None,
        })
        .await
        .unwrap();
    let told = async {
        while let Some(notification) = notifications.recv().await {
            if let DaemonNotification::SessionEvent(SessionEventParams { event, .. }) = notification
            {
                if names_the_config(&sandbox, &event) {
                    return;
                }
            }
        }
        panic!("the connection stays open");
    };
    tokio::time::timeout(DEADLINE, told)
        .await
        .expect("the subagent's transcript says config does not load");
    gate.open();
    settled_job(&sandbox, &client, &child).await;

    assert_eq!(
        broken.starts(),
        ["token-host\ntoken-host\n", "token-1\n"].map(str::to_owned),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: `/agent:<name>` while config does not load starts none of its
// servers, says so in the turn, and still starts the server the session's
// client passed in.
// Owner: daemon session commands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_command_starts_no_configured_server_while_config_does_not_load() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon("tool-call").await;
    let broken = BrokenConfig::open(&sandbox, &client).await;

    let command = format!("/agent:worker {}", bash_true());
    let (outcome, events) = turn(&sandbox, &client, &broken.session, &command).await;

    let notices = events
        .iter()
        .filter(|event| names_the_config(&sandbox, event))
        .count();
    assert!(
        matches!(outcome, TurnOutcome::Answered { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        (notices, broken.starts()),
        (
            1,
            ["token-host\ntoken-host\n", "token-1\n"].map(str::to_owned),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a secret stored for a server a hand edit moved never reaches the
// place it left, even from a saved session that reopens once config stops
// loading, on the last one the daemon read.
// Owner: stored MCP secrets (`daemon_host/mcp_secrets.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moved_servers_secret_stays_with_it_when_config_breaks() {
    let sandbox = Sandbox::new();
    let first = Probe::new(&sandbox);
    let second = first.moved("second.txt");
    let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    move_probe(&sandbox, &client, &first, "token-1").await;
    let session = sandbox.new_session(&client).await;
    // Saved, so the unload has a file to reopen.
    run(&sandbox, &client, &session, bash_true()).await;
    sandbox.wait_unloaded(&session, /*times*/ 1).await;

    move_probe(&sandbox, &client, &second, "token-2").await;
    sandbox.set_config("bypass", "[unclosed\n");
    run(&sandbox, &client, &session, bash_true()).await;

    assert_eq!(
        [first.starts(), second.starts()],
        ["token-1\n", "token-2\n"].map(str::to_owned),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
