use pretty_assertions::assert_eq;

use super::*;

// Covers: `rho/mcp/get` lists every running server oldest first, and a token's
// change finds the HTTP ones alone, with the store each reads.
// Owner: MCP server status records.
#[test]
fn running_servers_are_listed_oldest_first_and_the_http_ones_with_their_store() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let stdio = ServerRecord {
        transport: RecordedTransport::Stdio,
        pid: 42,
        started_at: 2_000,
    };
    let http = ServerRecord {
        transport: RecordedTransport::Http {
            url: "http://127.0.0.1:8765/mcp".to_owned(),
            credential_store: Some("file".to_owned()),
        },
        pid: 43,
        started_at: 3_000,
    };
    let _http_server = register(dir, "43-http", &http).unwrap();
    let _stdio_server = register(dir, "42-stdio", &stdio).unwrap();
    assert_eq!(running(dir).unwrap(), vec![stdio, http]);
    assert_eq!(
        running_http(dir).unwrap(),
        RunningHttpServers {
            servers: vec![RunningHttp {
                url: "http://127.0.0.1:8765/mcp".to_owned(),
                pid: 43,
                credential_store: Some(CredentialStoreBackend::File),
            }],
            unread: 0,
        }
    );
}

// Covers: whoever changes the tokens of the servers that run learns of each
// one: an earlier rho's, whose record names no credential store, or one in a
// store this rho does not know, is listed without it, and one whose record
// does not read is counted. Owner: MCP server status records.
#[test]
fn a_running_server_that_does_not_say_its_store_is_not_passed_over() {
    let home = tempfile::tempdir().unwrap();
    let servers = home.path().join(SERVERS);
    let url = "http://127.0.0.1:8765/mcp";
    let http = |rest: &str| {
        format!(r#"{{"transport": "http", "url": "{url}", "pid": 43, "started_at": 1{rest}}}"#)
    };
    let mut running = Vec::new();
    for (id, record) in [
        ("earlier", http("")),
        ("unknown", http(r#", "credential_store": "vault""#)),
        (
            "later",
            r#"{"transport": "carrier_pigeon", "pid": 43, "started_at": 1}"#.to_owned(),
        ),
    ] {
        let record: serde_json::Value = serde_json::from_str(&record).unwrap();
        running.push(Registration::register(&servers, id, &record).unwrap());
    }

    let without_store = RunningHttp {
        url: url.to_owned(),
        pid: 43,
        credential_store: None,
    };
    assert_eq!(
        running_http(home.path()).unwrap(),
        RunningHttpServers {
            servers: vec![without_store.clone(), without_store],
            unread: 1,
        }
    );
}
