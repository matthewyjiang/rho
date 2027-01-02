//! Which tools of an MCP server the user says only read, through the real
//! daemon: set in `config.toml` by a client, shown beside a session's tools.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{McpConfigGet, McpConfigSet, McpList, McpProbe, SessionMcp, SessionMcpReload},
    Client, ClientEnvironment, McpConfigGetParams, McpConfigSetParams, McpListParams,
    McpProbeOutcome, McpProbeParams, McpProbeServer, McpServer, McpServerChange, McpToolInfo,
    SecretMap, SessionId, SessionMcpParams, SessionMcpReloadOutcome, SessionMcpReloadParams,
    SessionSetup,
};
use serde_json::json;

use super::{
    mcp_reload::{bash_true, run},
    sessions::{Sandbox, DEADLINE},
};

/// A stdio MCP server whose tools say of themselves that they only read,
/// that they don't, or nothing, and one its config denies.
const SERVER: &str = r#"import json, sys
def tool(name, hint):
    extra = {} if hint is None else {"annotations": {"readOnlyHint": hint}}
    return {"name": name, "inputSchema": {"type": "object"}, **extra}
refreshed = False
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    method = message.get("method")
    if method == "initialize":
        result = {"protocolVersion": message["params"]["protocolVersion"],
                  "capabilities": {"tools": {"listChanged": True}},
                  "serverInfo": {"name": "tracker", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [tool("search", True), tool("write", False), tool("list", True if refreshed else None), tool("drop", False)]}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
    if method == "tools/list" and not refreshed and "refresh" in sys.argv:
        refreshed = True
        print(json.dumps({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}), flush=True)
"#;

async fn tools(client: &Client, session: &SessionId, server: &str) -> Option<Vec<McpToolInfo>> {
    let inventory = client
        .request::<SessionMcp>(&SessionMcpParams {
            session: session.clone(),
        })
        .await
        .unwrap();
    let named = |row: &rho_protocol::SessionMcpServer| row.identity == server;
    inventory.servers.into_iter().find(named)?.tools
}

// Covers: a mark a client saves in `config.toml` shows in a session that is
// open already, beside what the server says of the tool, and in a probe. It
// doesn't restart the server on a reload nor make the last start read as one
// of another configuration. A server the session's client brought has no
// marks, even under a name the user's config marks, so nothing but the
// user's config can say that a tool only reads.
// Owner: daemon MCP marks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mark_shows_at_once_and_only_on_the_users_own_server() {
    let sandbox = Sandbox::new();
    let server = sandbox.workspace.parent().unwrap().join("tracker.py");
    std::fs::write(&server, SERVER).unwrap();
    let script = server.display().to_string();
    sandbox.set_config(
        "bypass",
        &format!(
            "[mcp.servers.tracker]\ntransport = \"stdio\"\ncommand = \"python3\"\nargs = [{script:?}, \"refresh\"]\n\n[mcp.servers.tracker.tools]\ndeny = [\"drop\"]\n"
        ),
    );
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    run(&sandbox, &client, &session, bash_true()).await;
    // Only the hint changes. Reload must keep this running server.
    let before = tokio::time::timeout(DEADLINE, async {
        loop {
            let current = tools(&client, &session, "tracker").await;
            if current
                .iter()
                .flatten()
                .any(|tool| tool.name == "list" && tool.read_only_hint == Some(true))
            {
                break current;
            }
        }
    })
    .await
    .expect("the session shows the refreshed hint");

    let config = client
        .request::<McpConfigGet>(&McpConfigGetParams::default())
        .await
        .unwrap();
    let mut value = config.servers[0].value.clone();
    value["tools"]["read_only"] = json!(["search"]);
    let put = McpServerChange::Put {
        identity: "tracker".to_owned(),
        value,
        secrets: Vec::new(),
    };
    client
        .request::<McpConfigSet>(&McpConfigSetParams::new(config.revision, vec![put]))
        .await
        .unwrap();

    let after = tools(&client, &session, "tracker").await;
    let probed = client
        .request::<McpProbe>(&McpProbeParams::new(
            McpProbeServer::Saved {
                identity: "tracker".to_owned(),
            },
            sandbox.client_environment(),
        ))
        .await
        .unwrap();
    let McpProbeOutcome::Connected { tools: probed, .. } = probed.outcome else {
        panic!("the saved server did not connect");
    };
    let reloaded = client
        .request::<SessionMcpReload>(&SessionMcpReloadParams::new(session.clone()))
        .await
        .unwrap();
    let listed = client
        .request::<McpList>(&McpListParams::new(None, ClientEnvironment::default()))
        .await
        .unwrap();
    let brought = sandbox
        .new_session_with_setup(
            &client,
            SessionSetup {
                mcp_servers: vec![McpServer::Stdio {
                    name: "tracker".to_owned(),
                    command: "python3".into(),
                    args: vec![script],
                    env: SecretMap::default(),
                }],
                ..SessionSetup::default()
            },
        )
        .await;
    run(&sandbox, &client, &brought, bash_true()).await;
    let brought = tools(&client, &brought, "tracker").await;

    let shown = |search: Option<bool>, others: Option<bool>, list_hint| {
        vec![
            McpToolInfo::new("search", search, Some(true)),
            McpToolInfo::new("write", others, Some(false)),
            McpToolInfo::new("list", others, list_hint),
        ]
    };
    let mut unmarkable = shown(None, None, None);
    unmarkable.push(McpToolInfo::new("drop", None, Some(false)));
    assert_eq!(
        (
            before,
            after,
            probed,
            reloaded.outcome,
            listed.servers[0].seen.is_some(),
            brought
        ),
        (
            Some(shown(Some(false), Some(false), Some(true))),
            Some(shown(Some(true), Some(false), Some(true))),
            shown(Some(true), Some(false), None),
            SessionMcpReloadOutcome::Reloaded {
                kept: vec!["tracker".to_owned()],
                started: Vec::new(),
                stopped: Vec::new(),
            },
            true,
            Some(unmarkable),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
