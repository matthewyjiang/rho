use std::{collections::BTreeMap, path::Path, sync::Arc};

use pretty_assertions::assert_eq;
use rho_providers::credentials::MemoryCredentialStore;

use rho_sdk::tool::Tool;

use super::{McpBundle, McpReload, McpReloadChanges};
use crate::tools::mcp::{
    config::{McpConfig, McpSamplingPolicy, McpServerConfig, McpToolFilter, McpTransport},
    exported_name::namespaced_tool_name,
    secrets, McpAuthorizationMode, McpCatalog, McpRoots, McpServerStatus, McpSessionOptions,
    MCP_CONNECT_TEST_LOCK,
};

/// A stdio server that appends `<tool> <TOKEN>` to `log` when it starts,
/// exporting one tool named by its argument. `crash_tool`'s exits once it
/// has listed its tools.
const SERVER: &str = r#"import json, os, sys
log, tool = sys.argv[1], sys.argv[2]
with open(log, "a") as f:
    f.write(f"{tool} {os.environ.get('TOKEN', '-')}\n")
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    method = message.get("method")
    if method == "initialize":
        result = {
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "rho-test", "version": "1"}
        }
    elif method == "tools/list":
        result = {"tools": [{"name": tool, "inputSchema": {"type": "object"}}]}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
    if method == "tools/list" and tool == "crash_tool":
        sys.exit(0)
"#;

fn server(script: &Path, log: &Path, tool: &str, secrets: &[&str]) -> McpServerConfig {
    McpServerConfig {
        enabled: true,
        tools: McpToolFilter::default(),
        log_level: None,
        sampling: McpSamplingPolicy::Deny,
        transport: McpTransport::Stdio {
            command: "python3".into(),
            args: vec![
                script.display().to_string(),
                log.display().to_string(),
                tool.to_owned(),
            ],
            cwd: None,
            env: BTreeMap::new(),
            env_from_env: BTreeMap::new(),
            env_from_secret: secrets.iter().map(|name| (*name).to_owned()).collect(),
        },
        filesystem: None,
    }
}

fn config(servers: impl IntoIterator<Item = (&'static str, McpServerConfig)>) -> McpConfig {
    McpConfig {
        servers: servers
            .into_iter()
            .map(|(identity, server)| (identity.to_owned(), server))
            .collect(),
        invalid_servers: Vec::new(),
    }
}

fn tool_names(bundle: &McpBundle) -> Vec<String> {
    bundle.tools().iter().map(|tool| tool.spec().name).collect()
}

/// The servers started, sorted: they start concurrently.
fn starts(log: &Path) -> Vec<String> {
    let mut lines: Vec<String> = std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    lines.sort();
    lines
}

// Failure mode: a reload restarts servers that did not change (dropping
// their state), keeps one whose config or stored secret changed (so the
// change never reaches it), or leaves a removed server running with its
// tools still registered, or keeps one whose process died.
// Owner layer: MCP bundle reconciliation.
#[tokio::test]
async fn a_reload_restarts_only_the_servers_whose_start_changed() {
    let _guard = MCP_CONNECT_TEST_LOCK.lock().await;
    let directory = tempfile::tempdir().unwrap();
    let script = directory.path().join("server.py");
    std::fs::write(&script, SERVER).unwrap();
    let log = directory.path().join("log");
    let store = Arc::new(MemoryCredentialStore::default());
    let mut options = McpSessionOptions::new(
        12_000,
        McpRoots::default(),
        McpAuthorizationMode::NonInteractive,
        crate::session_environment::SessionEnvironment::default(),
    );
    options.secrets = store.clone();
    let server = |tool, secrets: &[&str]| server(&script, &log, tool, secrets);

    let first = McpBundle::connect(
        &config([
            ("same", server("same_tool", &[])),
            ("crashed", server("crash_tool", &[])),
            ("edited", server("old_tool", &[])),
            ("keyed", server("keyed_tool", &["TOKEN"])),
            ("removed", server("removed_tool", &[])),
        ]),
        options.clone(),
    )
    .await;
    let statuses = |outcome: &crate::tools::mcp::McpConnectOutcome| {
        outcome
            .report
            .servers
            .iter()
            .map(|server| (server.identity.clone(), server.status()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        statuses(&first),
        vec![
            ("crashed".to_owned(), McpServerStatus::Connected),
            ("edited".to_owned(), McpServerStatus::Connected),
            ("keyed".to_owned(), McpServerStatus::NeedsSecret),
            ("removed".to_owned(), McpServerStatus::Connected),
            ("same".to_owned(), McpServerStatus::Connected),
        ]
    );

    let crashed = first.bundle.as_ref().unwrap().peer("crashed").await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !crashed.is_transport_closed() {
        assert!(
            std::time::Instant::now() < deadline,
            "crash_tool never exited"
        );
        tokio::task::yield_now().await;
    }
    secrets::store(store.as_ref(), "keyed", "TOKEN", "token-1").unwrap();
    let McpReload {
        outcome: second,
        changes,
        retired,
        added,
    } = McpBundle::reload(
        first.bundle,
        McpCatalog::default(),
        &config([
            ("same", server("same_tool", &[])),
            ("crashed", server("crash_tool", &[])),
            ("edited", server("new_tool", &[])),
            ("keyed", server("keyed_tool", &["TOKEN"])),
            ("added", server("added_tool", &[])),
        ]),
        &options,
    )
    .await;
    let bundle = second.bundle.as_ref().expect("servers connected");
    let names = tool_names(bundle);
    bundle.close().await;
    let named = |tools: &[Arc<dyn Tool>]| {
        let mut names: Vec<String> = tools.iter().map(|tool| tool.spec().name).collect();
        names.sort();
        names
    };

    assert_eq!(
        (starts(&log), changes, names, named(&retired), named(&added)),
        (
            // `same` started once, `crashed` again, and `keyed` once it had
            // its secret.
            vec![
                "added_tool -".to_owned(),
                "crash_tool -".to_owned(),
                "crash_tool -".to_owned(),
                "keyed_tool token-1".to_owned(),
                "new_tool -".to_owned(),
                "old_tool -".to_owned(),
                "removed_tool -".to_owned(),
                "same_tool -".to_owned(),
            ],
            McpReloadChanges {
                kept: vec!["same".to_owned()],
                started: vec![
                    "added".to_owned(),
                    "crashed".to_owned(),
                    "edited".to_owned(),
                    "keyed".to_owned(),
                ],
                stopped: vec!["removed".to_owned()],
            },
            vec![
                namespaced_tool_name("added", "added_tool"),
                namespaced_tool_name("crashed", "crash_tool"),
                namespaced_tool_name("edited", "new_tool"),
                namespaced_tool_name("keyed", "keyed_tool"),
                namespaced_tool_name("same", "same_tool"),
            ],
            vec![
                namespaced_tool_name("crashed", "crash_tool"),
                namespaced_tool_name("edited", "old_tool"),
                namespaced_tool_name("removed", "removed_tool"),
            ],
            vec![
                namespaced_tool_name("added", "added_tool"),
                namespaced_tool_name("crashed", "crash_tool"),
                namespaced_tool_name("edited", "new_tool"),
                namespaced_tool_name("keyed", "keyed_tool"),
            ],
        )
    );
}
