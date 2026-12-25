use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{GrantWorkspaces, SessionId};

use super::*;
use crate::app::{
    http_guard::sha256_hex,
    mcp_server::{
        status::uses::{TokenUse, UsedBy},
        tokens::{MachineArgument, Rotation},
    },
};

// Covers: rho/mcp/get answers each running server, each token with what it
// reaches and its last use and client, and each webhook with its host and
// last delivery, and returns no secret: no token secret or hash, and none
// of a webhook's URL but its host, nor its bearer secret. Uses of a revoked
// token and deliveries to a removed webhook are left out.
// Owner: MCP server status report.
#[test]
fn the_report_shows_servers_tokens_and_webhooks_without_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().canonicalize().unwrap();
    let mut tokens = TokenSet::default();
    let grok_secret = tokens
        .rotate(
            "grok",
            Rotation {
                access: Some(Access::Write),
                workspaces: vec![workspace.clone()],
                machines: Some(vec![MachineArgument {
                    machine: "mac".to_owned(),
                    folder: Some(PathBuf::from("/Users/matt/src")),
                }]),
            },
        )
        .unwrap();
    let unused_secret = tokens
        .rotate(
            "unused",
            Rotation {
                access: None,
                workspaces: vec![workspace.clone()],
                machines: None,
            },
        )
        .unwrap();
    let mut webhooks = WebhookSet::default();
    webhooks
        .upsert(
            "cursor",
            "https://hooks.example.com:8443/routines/rt_SECRETPATH?key=SECRETQUERY",
            "SECRETBEARER",
            &["grok".to_owned()],
        )
        .unwrap();
    let uses = TokenUses(BTreeMap::from([
        (
            "grok".to_owned(),
            TokenUse {
                last_used: 5_000,
                client: Some(UsedBy {
                    name: "Grok Bot".to_owned(),
                    version: "2.1.0".to_owned(),
                }),
            },
        ),
        (
            "revoked".to_owned(),
            TokenUse {
                last_used: 4_000,
                client: None,
            },
        ),
    ]));
    let deliveries = BTreeMap::from([
        (
            "cursor".to_owned(),
            DeliveryRecord {
                at: 4_500,
                session: SessionId::new("s-1"),
                result: DeliveryResult::Delivered(202),
                ended: None,
            },
        ),
        (
            "removed".to_owned(),
            DeliveryRecord {
                at: 4_600,
                session: SessionId::new("s-2"),
                result: DeliveryResult::Failed("answer 500".to_owned()),
                ended: None,
            },
        ),
    ]);
    let servers = [
        ServerRecord {
            transport: RecordedTransport::Stdio,
            pid: 42,
            started_at: 1_000,
        },
        ServerRecord {
            transport: RecordedTransport::Http {
                url: "http://127.0.0.1:8765/mcp".to_owned(),
                credential_store: None,
            },
            pid: 43,
            started_at: 2_000,
        },
    ];

    let report = response(&servers, &tokens, &uses, &webhooks, &deliveries);

    assert_eq!(
        report,
        McpGetResponse::new(
            vec![
                McpServeServer::new(McpServeTransport::Stdio, 42, 1_000),
                McpServeServer::new(
                    McpServeTransport::http("http://127.0.0.1:8765/mcp"),
                    43,
                    2_000
                ),
            ],
            vec![
                McpServeToken::new(
                    "grok",
                    GrantAccess::Write,
                    vec![workspace.clone()],
                    vec![McpServeTokenMachine::new(
                        "mac",
                        GrantWorkspaces::Only(vec![PathBuf::from("/Users/matt/src")]),
                    )],
                )
                .with_last_use(Some(McpServeTokenUse::new(
                    5_000,
                    Some(McpServeClient::new("Grok Bot", "2.1.0")),
                ))),
                McpServeToken::new("unused", GrantAccess::Read, vec![workspace], Vec::new()),
            ],
            vec![
                McpServeWebhook::new("cursor", "hooks.example.com", vec!["grok".to_owned()])
                    .with_last_delivery(Some(McpServeDelivery::new(
                        4_500,
                        SessionId::new("s-1"),
                        McpServeDeliveryResult::delivered(202),
                    )))
            ],
        )
    );
    let wire = serde_json::to_string(&report).unwrap();
    for secret in [
        grok_secret.clone(),
        sha256_hex(&grok_secret),
        unused_secret.clone(),
        sha256_hex(&unused_secret),
        "SECRETPATH".to_owned(),
        "SECRETQUERY".to_owned(),
        "SECRETBEARER".to_owned(),
    ] {
        assert!(!wire.contains(&secret), "the report holds {secret:?}");
    }
}
