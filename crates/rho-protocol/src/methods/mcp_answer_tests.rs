use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::methods::{McpSecretKind, SessionMcpStatus};

fn server(status: SessionMcpStatus, error: Option<&str>) -> SessionMcpServer {
    SessionMcpServer {
        identity: "github".into(),
        enabled: true,
        status,
        tool_count: 0,
        detail: "streamable HTTP · https://example.com/mcp".into(),
        error: error.map(str::to_owned),
    }
}

// Covers: a server's `missing_secrets` rides flat beside the fields of
// `SessionMcpServer`, so a client that reads only `SessionMcpServer` reads
// the same server, and a server from a daemon that predates the field reads
// as waiting for none.
// Owner: protocol wire contract.
#[test]
fn a_session_mcp_servers_missing_secrets_ride_beside_it() {
    let server = server(SessionMcpStatus::NeedsSecret, Some("needs stored secret"));
    let answer = SessionMcpServerAnswer::new(
        server.clone(),
        vec![McpSecretSlot::new(McpSecretKind::Header, "Authorization")],
    );
    let wire = json!({
        "identity": "github",
        "enabled": true,
        "status": "needs_secret",
        "tool_count": 0,
        "detail": "streamable HTTP · https://example.com/mcp",
        "error": "needs stored secret",
        "missing_secrets": [{"kind": "header", "name": "Authorization"}],
    });
    let mut predating = wire.clone();
    predating.as_object_mut().unwrap().remove("missing_secrets");

    assert_eq!(
        (
            serde_json::to_value(&answer).unwrap(),
            serde_json::from_value::<SessionMcpServer>(wire.clone()).unwrap(),
            serde_json::from_value::<SessionMcpServerAnswer>(predating).unwrap(),
        ),
        (wire, server.clone(), SessionMcpServerAnswer::from(server)),
    );
}
