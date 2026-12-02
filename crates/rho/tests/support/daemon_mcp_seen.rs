//! How a session on the daemon last started each MCP server, as
//! `rho/mcp/list` shows it beside the server's configuration.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{McpList, McpSecretSet},
    ClientEnvironment, ConfiguredMcpServer, McpListParams, McpSecretKind, McpSecretSetParams,
    McpSecretSlot, McpSeenOutcome,
};

use super::{
    mcp_reload::{bash_true, run, Probe},
    sessions::Sandbox,
};

/// Each listed server's identity and how a session last found it, with a
/// failure's prose reduced to whether it has any.
fn seen_outcomes(servers: &[ConfiguredMcpServer]) -> Vec<(String, Option<McpSeenOutcome>)> {
    servers
        .iter()
        .map(|server| {
            let outcome = server.seen.as_ref().map(|seen| match &seen.outcome {
                McpSeenOutcome::Failed { error } if !error.is_empty() => McpSeenOutcome::Failed {
                    error: "<error>".to_owned(),
                },
                outcome => outcome.clone(),
            });
            (server.identity.clone(), outcome)
        })
        .collect()
}

// Covers: `rho/mcp/list` shows how a session on the daemon last started each
// server (connected with its tools, waiting for a secret, or failed), and
// forgets a start once the server's configuration or stored secrets change,
// so a settings screen never shows an outcome its next start would not have.
// Owner: daemon configuration listing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_list_shows_how_a_session_last_started_each_server() {
    let sandbox = Sandbox::new();
    let probe = Probe::new(&sandbox);
    let broken = "[mcp.servers.broken]\ntransport = \"stdio\"\ncommand = \"python3\"\nargs = [\"-c\", \"raise SystemExit(3)\"]\n";
    let servers = format!(
        "{}{}{broken}",
        probe.named("probe", ""),
        probe.named("locked", "env_from_secret = [\"TOKEN\"]"),
    );
    sandbox.set_config("bypass", &servers);
    let client = sandbox.start_daemon("tool-call").await;
    let list = || async {
        client
            .request::<McpList>(&McpListParams::new(None, ClientEnvironment::default()))
            .await
            .unwrap()
            .servers
    };
    let before = list().await;
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let session = sandbox.new_session(&client).await;
    run(&sandbox, &client, &session, bash_true()).await;
    let started = list().await;
    sandbox.set_config("bypass", &servers.replace("SystemExit(3)", "SystemExit(4)"));
    client
        .request::<McpSecretSet>(&McpSecretSetParams::new("locked", "TOKEN", "token"))
        .await
        .unwrap();
    let edited = list().await;

    let failed = McpSeenOutcome::Failed {
        error: "<error>".to_owned(),
    };
    let connected = McpSeenOutcome::Connected { tool_count: 1 };
    let locked = McpSeenOutcome::NeedsSecret {
        missing: vec![McpSecretSlot::new(McpSecretKind::Env, "TOKEN")],
    };
    let named = |outcomes: [Option<McpSeenOutcome>; 3]| {
        ["broken", "locked", "probe"]
            .into_iter()
            .map(str::to_owned)
            .zip(outcomes)
            .collect::<Vec<_>>()
    };
    assert!(
        started
            .iter()
            .filter_map(|server| server.seen.as_ref())
            .all(|seen| seen.at >= since),
        "{started:?}"
    );
    assert_eq!(
        [
            seen_outcomes(&before),
            seen_outcomes(&started),
            seen_outcomes(&edited)
        ],
        [
            named([None, None, None]),
            named([Some(failed), Some(locked), Some(connected.clone())]),
            named([None, None, Some(connected)]),
        ],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
