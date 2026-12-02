//! Reloading a daemon session's MCP servers in place, through the real
//! binary: from a client (`rho/session/mcp/reload`) and from the agent's
//! `mcp_reload` tool.

use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        JobList, McpSecretSet, SessionAnswer, SessionMcp, SessionMcpReload,
        SessionMcpReloadAnswered,
    },
    Ask, Client, InputAnswer, JobListParams, JobState, McpSecretKind, McpSecretSetParams,
    McpSecretSlot, SecretAsk, SecretAsks, SecretDestination, SecretValue, SessionAnswerParams,
    SessionId, SessionMcpParams, SessionMcpReloadOutcome, SessionMcpReloadParams, SessionMcpStatus,
    SessionSetup,
};
use serde_json::json;

use super::sessions::{settled_job, Sandbox};

/// A stdio MCP server serving one tool, `search`, that appends the `TOKEN`
/// it started with to the log beside it.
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
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#,
        )
        .unwrap();
        probe
    }

    /// Its `[mcp.servers.probe]` table, with `extra` lines.
    fn table(&self, extra: &str) -> String {
        self.named("probe", extra)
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
        .request::<SessionMcpReloadAnswered>(&SessionMcpReloadParams::new(session.clone()))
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
                .map(|row| (row.server.status, row.missing_secrets.as_slice()))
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

    // Hidden until `tool_search` loads it, as an agent finds it.
    let search =
        json!({"id": "search", "name": "tool_search", "arguments": {"query": "mcp_reload"}});
    run(&sandbox, &client, &session, search).await;
    sandbox.set_config("bypass", &probe.table(""));
    let reload = json!({"id": "reload", "name": "mcp_reload", "arguments": {}});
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

/// Every file under `root` that holds `needle`, relative to `root`.
fn files_holding(root: &Path, needle: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut directories = vec![root.to_path_buf()];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                directories.push(path);
            } else if std::fs::read(&path).is_ok_and(|bytes| {
                bytes
                    .windows(needle.len())
                    .any(|window| window == needle.as_bytes())
            }) {
                found.push(path.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    found.sort();
    found
}

// Covers: in a session whose client masks secret asks, the agent's
// `mcp_request_secret` opens one clients see as the server and name; a
// person's answer is stored where `rho mcp secret set` stores it, so a
// reload starts the server with it; and the value lands nowhere else the
// daemon writes: not the transcript, the tool result, nor the log. A
// session whose client does not mask them has no such tool, so its agent
// never asks.
// Owner: daemon secret asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_the_agent_asks_for_is_stored_for_its_server_alone() {
    const VALUE: &str = "tok-asked-7f3e";
    let sandbox = Sandbox::new();
    let probe = Probe::new(&sandbox);
    sandbox.set_config("bypass", &probe.table("env_from_secret = [\"TOKEN\"]"));
    let client = sandbox.start_daemon("tool-call").await;
    let search = json!({"id": "search", "name": "tool_search", "arguments": {"query": "mcp_request_secret"}});
    let ask = json!({"id": "ask", "name": "mcp_request_secret", "arguments": {"server": "probe", "name": "TOKEN", "reason": "the probe reads it"}});
    let unmasked = sandbox.new_session(&client).await;
    run(&sandbox, &client, &unmasked, search.clone()).await;
    run(&sandbox, &client, &unmasked, ask.clone()).await;
    let unmasked_job = settled_job(&sandbox, &client, &unmasked).await;

    let session = sandbox
        .new_session_with_setup(
            &client,
            SessionSetup {
                secret_asks: SecretAsks::Shown,
                ..SessionSetup::default()
            },
        )
        .await;
    run(&sandbox, &client, &session, search).await;
    sandbox.prompt_tool_call(&client, &session, &ask).await;
    let request = sandbox
        .poll_until("the turn to ask for the secret", async || {
            let jobs = client.request::<JobList>(&JobListParams {}).await.unwrap();
            let job = jobs.jobs.into_iter().find(|job| {
                job.session.as_ref() == Some(&session) && job.state == JobState::WaitingForInput
            })?;
            job.live?.inputs.into_iter().next()
        })
        .await;
    client
        .request::<SessionAnswer>(&SessionAnswerParams {
            session: session.clone(),
            request: request.id,
            answer: InputAnswer::Secret {
                value: SecretValue::new(VALUE),
            },
        })
        .await
        .unwrap();
    settled_job(&sandbox, &client, &session).await;
    let reloaded = client
        .request::<SessionMcpReload>(&SessionMcpReloadParams::new(session))
        .await
        .unwrap();

    let root = sandbox.workspace.parent().unwrap();
    assert_eq!(
        (
            unmasked_job.state,
            request.ask,
            reloaded.outcome,
            probe.starts(),
            files_holding(root, VALUE),
        ),
        (
            JobState::Completed,
            Ask::Secret(SecretAsk {
                server: "probe".into(),
                name: "TOKEN".into(),
                reason: Some("the probe reads it".into()),
                destination: SecretDestination::Process {
                    command: "python3".into(),
                    args: vec![path(&probe.server), path(&probe.log)],
                },
            }),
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
