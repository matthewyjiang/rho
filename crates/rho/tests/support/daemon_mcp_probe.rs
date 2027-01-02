//! `rho/mcp/probe`, a settings form's "Test connection", through the real
//! daemon: a saved server or a draft started once, its tools listed, then
//! stopped, with nothing written.

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::McpProbe, ClientEnvironment, McpProbeDraft, McpProbeOutcome, McpProbeParams,
    McpProbeSecret, McpProbeServer, McpSecretKind, McpSecretSlot, McpToolInfo,
};
use serde_json::{json, Value};

use super::sessions::Sandbox;

/// A stdio MCP server serving one tool, `search`, that appends the `TOKEN`
/// it started with to `log`, and gives it as its version, as a careless
/// server might. Given a second argument, `broken`, it answers
/// `tools/list` with an error, and exits once its input closes.
const SERVER: &str = r#"import json, os, sys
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
                  "serverInfo": {"name": "probe", "version": os.environ.get("TOKEN", "1.2")}}
    elif method == "tools/list" and sys.argv[2:] == ["broken"]:
        print(json.dumps({"jsonrpc": "2.0", "id": message["id"],
                          "error": {"code": -32603, "message": "index offline"}}), flush=True)
        continue
    elif method == "tools/list":
        result = {"tools": [{"name": "search", "inputSchema": {"type": "object"}}]}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#;

/// `outcome` with what varies from run to run reduced: the time a start
/// took, and the prose of an error.
fn steady(outcome: McpProbeOutcome) -> McpProbeOutcome {
    match outcome {
        McpProbeOutcome::Connected {
            server_name,
            server_version,
            tools,
            ..
        } => McpProbeOutcome::Connected {
            server_name,
            server_version,
            tools,
            elapsed_ms: 0,
        },
        McpProbeOutcome::SpawnFailed { .. } => McpProbeOutcome::SpawnFailed {
            error: "<error>".to_owned(),
        },
        McpProbeOutcome::Failed { stderr_tail, .. } => McpProbeOutcome::Failed {
            error: "<error>".to_owned(),
            stderr_tail,
        },
        outcome => outcome,
    }
}

fn path(path: &Path) -> String {
    path.display().to_string()
}

// Covers: a client tests a saved server and drafts before saving them: a
// draft starts with the secret values the form holds, without storing them,
// and with the saved inline values it keeps,
// a draft missing one names it, a program that exits early reports its exit
// code and the end of its standard error with every value it was given
// redacted, secrets and its config's own `env` and `env_from_env` values
// alike, a server that fails after its handshake reports the failure, not
// the clean exit rho's closing its input causes, and one that cannot start
// says so; none of it changes `config.toml`.
// Owner: daemon MCP probe.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_tests_saved_and_draft_mcp_servers_without_writing_anything() {
    let sandbox = Sandbox::new();
    let root = sandbox.workspace.parent().unwrap();
    let (server, log) = (root.join("server.py"), root.join("mcp.txt"));
    std::fs::write(&server, SERVER).unwrap();
    // Writes the values its config gives it to its standard error and exits.
    let echo = root.join("echo.py");
    std::fs::write(
        &echo,
        "import os, sys\nsys.stderr.write('echo: ' + os.environ['LITERAL'] + ' ' + os.environ['FROM_ENV'] + ' flag=' + os.environ['FLAG'] + ' v1.10\\n')\nsys.exit(4)\n",
    )
    .unwrap();
    let stdio = |extra: Value| {
        let mut value = json!({
            "transport": "stdio",
            "command": "python3",
            "args": [path(&server), path(&log)],
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        value
    };
    sandbox.set_config(
        "bypass",
        &format!(
            "[mcp.servers.saved]\ntransport = \"stdio\"\ncommand = \"python3\"\nargs = [{:?}, {:?}]\nenv_from_secret = [\"TOKEN\"]\n\n[mcp.servers.inline]\ntransport = \"stdio\"\ncommand = \"python3\"\nargs = [{:?}, {:?}]\nenv = {{ TOKEN = \"inline-token\" }}\n\n[mcp.servers.echo]\ntransport = \"stdio\"\ncommand = \"python3\"\nargs = [{:?}]\nenv = {{ LITERAL = \"literal-value-123\", FLAG = \"1\" }}\nenv_from_env = {{ FROM_ENV = \"PROBE_FROM_ENV\" }}\n",
            path(&server),
            path(&log),
            path(&server),
            path(&log),
            path(&echo),
        ),
    );
    let config = std::fs::read_to_string(&sandbox.isolated.config_path).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let locked = json!({"env_from_secret": ["TOKEN"]});
    let cases = [
        McpProbeServer::Draft(McpProbeDraft::new(stdio(json!({})))),
        McpProbeServer::Draft(
            McpProbeDraft::new(stdio(locked.clone()))
                .with_identity("saved")
                .with_secrets(vec![McpProbeSecret::new("TOKEN", "typed-token")]),
        ),
        // The draft's value was not stored, so the saved server still
        // waits for its secret.
        McpProbeServer::Saved {
            identity: "saved".to_owned(),
        },
        McpProbeServer::Draft(McpProbeDraft::new(stdio(locked))),
        // `config/get` names the saved `env` entry without its value, so
        // the draft keeps it as a put would.
        McpProbeServer::Draft(
            McpProbeDraft::new(stdio(json!({})))
                .with_identity("inline")
                .with_keep(vec![McpSecretSlot::new(McpSecretKind::Env, "TOKEN")]),
        ),
        McpProbeServer::Draft(
            McpProbeDraft::new(json!({
                "transport": "stdio",
                "command": "python3",
                "args": ["-c", "import os, sys; sys.stderr.write('boom: bad token ' + os.environ['TOKEN'] + '\\n'); sys.exit(3)"],
                "env_from_secret": ["TOKEN"],
            }))
            .with_secrets(vec![McpProbeSecret::new("TOKEN", "typed-token")]),
        ),
        // Values its config holds and reads from the client's environment
        // are redacted as secrets are; a short flag only where it stands
        // alone.
        McpProbeServer::Saved {
            identity: "echo".to_owned(),
        },
        McpProbeServer::Draft(McpProbeDraft::new(json!({
            "transport": "stdio",
            "command": "python3",
            "args": [path(&server), path(&log), "broken"],
        }))),
        McpProbeServer::Draft(McpProbeDraft::new(json!({
            "transport": "stdio",
            "command": "rho-no-such-mcp-server",
        }))),
    ];

    let environment: ClientEnvironment = sandbox
        .client_environment()
        .into_iter()
        .chain([("PROBE_FROM_ENV".to_owned(), "env-value-456".to_owned())])
        .collect();
    let mut outcomes = Vec::new();
    for server in cases {
        let answer = client
            .request::<McpProbe>(&McpProbeParams::new(server, environment.clone()))
            .await
            .unwrap();
        outcomes.push(steady(answer.outcome));
    }

    // A server that echoes the secret it started with, typed in or kept,
    // has it redacted.
    let connected = |version: &str| McpProbeOutcome::Connected {
        server_name: Some("probe".to_owned()),
        server_version: Some(version.to_owned()),
        tools: vec![McpToolInfo::new(
            "search",
            /*read_only*/ Some(false),
            /*read_only_hint*/ None,
        )],
        elapsed_ms: 0,
    };
    let needs_token = McpProbeOutcome::NeedsSecret {
        missing: vec![McpSecretSlot::new(McpSecretKind::Env, "TOKEN")],
    };
    assert_eq!(
        (
            outcomes,
            std::fs::read_to_string(&log).unwrap_or_default(),
            std::fs::read_to_string(&sandbox.isolated.config_path).unwrap() == config,
        ),
        (
            vec![
                connected("1.2"),
                connected("[redacted]"),
                needs_token.clone(),
                needs_token,
                connected("[redacted]"),
                McpProbeOutcome::Exited {
                    exit_code: Some(3),
                    stderr_tail: Some("boom: bad token [redacted]".to_owned()),
                },
                McpProbeOutcome::Exited {
                    exit_code: Some(4),
                    stderr_tail: Some(
                        "echo: [redacted] [redacted] flag=[redacted] v1.10".to_owned()
                    ),
                },
                McpProbeOutcome::Failed {
                    error: "<error>".to_owned(),
                    stderr_tail: None,
                },
                McpProbeOutcome::SpawnFailed {
                    error: "<error>".to_owned(),
                },
            ],
            "unset\ntyped-token\ninline-token\nunset\n".to_owned(),
            true,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
