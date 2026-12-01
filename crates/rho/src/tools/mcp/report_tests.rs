use std::collections::BTreeMap;

use pretty_assertions::assert_eq;

use std::path::Path;

use rho_protocol::{
    McpSecretKind, McpSecretSlot, SessionMcpInventory, SessionMcpInventoryAnswer, SessionMcpMode,
    SessionMcpStatus,
};

use super::{
    McpLoadMode, McpServerReport, McpServerStatus, McpSessionReport, McpSessionSummary,
    McpTransportSummary,
};
use crate::tools::mcp::config::{
    McpConfig, McpSamplingPolicy, McpServerConfig, McpToolFilter, McpTransport,
};
use crate::{app::session_mcp::session_mcp_inventory, tools::mcp::McpCatalog};

/// `answer` as a client that reads only [`SessionMcpInventory`] gets it,
/// as rho's TUI does.
fn as_read_by_client(answer: SessionMcpInventoryAnswer) -> SessionMcpInventory {
    serde_json::from_value(serde_json::to_value(answer).unwrap()).unwrap()
}

fn stdio_server(enabled: bool) -> McpServerConfig {
    McpServerConfig {
        enabled,
        tools: McpToolFilter::default(),
        log_level: None,
        sampling: McpSamplingPolicy::Deny,
        transport: McpTransport::Stdio {
            command: "sleep".into(),
            args: vec!["30".into()],
            cwd: None,
            env: BTreeMap::new(),
            env_from_env: BTreeMap::new(),
            env_from_secret: Vec::new(),
        },
        filesystem: None,
    }
}

// Covers: a deferred connect inventory must show enabled servers as connecting, not failed or not-loaded.
// Owner: MCP inventory
#[test]
fn connecting_inventory_is_in_flight_not_a_problem() {
    let config = McpConfig {
        servers: BTreeMap::from([
            ("slow".into(), stdio_server(true)),
            ("off".into(), stdio_server(false)),
        ]),
        invalid_servers: Vec::new(),
    };
    let report = McpSessionReport::from_config_connecting(&config);
    let summary = report.summary();
    assert_eq!(summary.mode, McpLoadMode::Native);
    assert_eq!(summary.connecting, 1);
    assert_eq!(summary.connected, 0);
    assert_eq!(summary.problems, 0);
    assert_eq!(
        report.find("slow").map(|server| server.status()),
        Some(McpServerStatus::Connecting)
    );
    assert_eq!(
        report.find("off").map(|server| server.status()),
        Some(McpServerStatus::Disabled)
    );
}

// Covers: a daemon session's inventory summarizes as the session's own
// report does, so `/doctor` reports the same MCP row on either host. A status
// or mode from a newer daemon must not read as healthy.
// Owner: MCP inventory
#[test]
fn inventory_summary_matches_the_session_report() {
    let report = McpSessionReport {
        mode: McpLoadMode::Native,
        servers: vec![
            McpServerReport::connecting("slow", &stdio_server(true)),
            McpServerReport::disabled("off", &stdio_server(false)),
            McpServerReport::invalid("bad", "missing command"),
            McpServerReport::failed(
                "down",
                McpTransportSummary::StreamableHttp {
                    url: "https://example.com/mcp".into(),
                },
                "connection refused",
            ),
        ],
    };
    let summary = report.summary();
    let mut inventory = as_read_by_client(session_mcp_inventory(
        &report,
        &McpCatalog::default(),
        Path::new("config.toml"),
    ));
    assert_eq!(McpSessionSummary::of_inventory(&inventory), Some(summary));

    inventory.servers[0].status = SessionMcpStatus::Unknown;
    assert_eq!(
        McpSessionSummary::of_inventory(&inventory),
        Some(McpSessionSummary {
            connecting: 0,
            problems: summary.problems + 1,
            ..summary
        })
    );

    inventory.mode = SessionMcpMode::Unknown;
    assert_eq!(McpSessionSummary::of_inventory(&inventory), None);
}

// Covers: a daemon session's inventory gives each failed, timed-out,
// secret-waiting or invalid server its error as one line beside `detail`,
// and none to a server without one or with a blank one, so a client can lead
// with it without parsing `detail`; a server waiting for stored secrets also
// names each, with where its value goes, so a client can offer a field for
// it without parsing `error`, in the inventory and in the CLI's JSON.
// Owner: MCP inventory
#[test]
fn inventory_rows_carry_each_problem_servers_error() {
    let http = || McpTransportSummary::StreamableHttp {
        url: "https://example.com/mcp".into(),
    };
    let report = McpSessionReport {
        mode: McpLoadMode::Native,
        servers: vec![
            McpServerReport::connecting("slow", &stdio_server(true)),
            McpServerReport::disabled("off", &stdio_server(false)),
            McpServerReport::not_loaded("later", &stdio_server(true)),
            McpServerReport::invalid("bad", "missing field `command`\n"),
            McpServerReport::failed("down", http(), "connection refused:\n  port 443"),
            McpServerReport::timed_out("stuck", http(), 30),
            McpServerReport::failed("mute", http(), " \n"),
            McpServerReport::needs_secrets(
                "vault",
                http(),
                vec![McpSecretSlot::new(McpSecretKind::Header, "Authorization")],
            ),
        ],
    };

    let inventory =
        session_mcp_inventory(&report, &McpCatalog::default(), Path::new("config.toml"));

    let rows: Vec<_> = inventory
        .servers
        .iter()
        .map(|row| {
            (
                row.server.identity.as_str(),
                row.server.status,
                row.server.error.as_deref(),
                row.missing_secrets.as_slice(),
            )
        })
        .collect();
    let header = [McpSecretSlot::new(McpSecretKind::Header, "Authorization")];
    assert_eq!(
        rows,
        vec![
            ("slow", SessionMcpStatus::Connecting, None, &[][..]),
            ("off", SessionMcpStatus::Disabled, None, &[]),
            ("later", SessionMcpStatus::NotLoaded, None, &[]),
            (
                "bad",
                SessionMcpStatus::InvalidConfig,
                Some("missing field `command`"),
                &[]
            ),
            (
                "down",
                SessionMcpStatus::Failed,
                Some("connection refused: port 443"),
                &[]
            ),
            (
                "stuck",
                SessionMcpStatus::TimedOut,
                Some("exceeded 30s startup budget"),
                &[]
            ),
            ("mute", SessionMcpStatus::Failed, None, &[]),
            (
                "vault",
                SessionMcpStatus::NeedsSecret,
                Some(
                    "needs stored secret `Authorization`; store each with `rho mcp secret set vault <name>`"
                ),
                &header[..]
            ),
        ]
    );
    // `rho mcp list --connect --json` lists the same slots.
    assert_eq!(
        serde_json::to_value(report.find("vault").unwrap()).unwrap()["missing_secrets"],
        serde_json::json!([{"kind": "header", "name": "Authorization"}])
    );
}

// Covers: a deferred connect that never reports back fails each server still
// connecting with its error on one line, as every other recorded error is,
// and leaves the servers that settled alone.
// Owner: MCP inventory
#[test]
fn a_connect_that_never_finished_fails_each_connecting_server_on_one_line() {
    let mut report = McpSessionReport {
        mode: McpLoadMode::Native,
        servers: vec![
            McpServerReport::connecting("slow", &stdio_server(true)),
            McpServerReport::disabled("off", &stdio_server(false)),
        ],
    };

    report.fail_connecting("MCP connect did not finish: task panicked\n  at src/lib.rs:1\n");

    let inventory =
        session_mcp_inventory(&report, &McpCatalog::default(), Path::new("config.toml"));
    let rows: Vec<_> = inventory
        .servers
        .iter()
        .map(|row| {
            (
                row.server.identity.as_str(),
                row.server.status,
                row.server.error.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                "slow",
                SessionMcpStatus::Failed,
                Some("MCP connect did not finish: task panicked at src/lib.rs:1")
            ),
            ("off", SessionMcpStatus::Disabled, None),
        ]
    );
}
