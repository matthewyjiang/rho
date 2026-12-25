use std::fs;

use pretty_assertions::assert_eq;

use super::*;

// Covers: a server reads as running only while it holds its lock, so a
// killed server, whose files stay behind, reads as gone, and the next
// server to start sweeps those files away; one that stops cleanly removes
// its own. Owner: MCP server status records.
#[test]
fn a_server_reads_as_running_only_while_it_holds_its_lock() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let servers = dir.join(SERVERS);
    fs::create_dir_all(&servers).unwrap();
    // What a killed server leaves: its record, and a lock nothing holds.
    let killed = ServerRecord {
        transport: RecordedTransport::Stdio,
        pid: 41,
        started_at: 1_000,
    };
    fs::write(
        servers.join("killed.json"),
        serde_json::to_vec(&killed).unwrap(),
    )
    .unwrap();
    fs::write(servers.join("killed.lock"), b"").unwrap();
    assert_eq!(running(dir).unwrap(), Vec::<ServerRecord>::new());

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
    let http_server = Registration::register(dir, "43-http", &http).unwrap();
    let stdio_server = Registration::register(dir, "42-stdio", &stdio).unwrap();
    assert_eq!(running(dir).unwrap(), vec![stdio.clone(), http.clone()]);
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
    let mut left: Vec<_> = fs::read_dir(&servers)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [
            "42-stdio.json",
            "42-stdio.lock",
            "43-http.json",
            "43-http.lock"
        ]
    );

    drop(stdio_server);
    assert_eq!(running(dir).unwrap(), vec![http]);
    drop(http_server);
    assert_eq!(fs::read_dir(&servers).unwrap().count(), 0);
}

// Covers: whoever changes the tokens of the servers that run learns of each
// one: an earlier rho's, whose record names no credential store, or one in a
// store this rho does not know, is listed without it, and one whose record
// does not read is counted. Owner: MCP server status records.
#[test]
fn a_running_server_that_does_not_say_its_store_is_not_passed_over() {
    let home = tempfile::tempdir().unwrap();
    let servers = home.path().join(SERVERS);
    fs::create_dir_all(&servers).unwrap();
    let url = "http://127.0.0.1:8765/mcp";
    let http = |rest: &str| {
        format!(r#"{{"transport": "http", "url": "{url}", "pid": 43, "started_at": 1{rest}}}"#)
    };
    let mut locks = Vec::new();
    for (id, record) in [
        ("earlier", http("")),
        ("unknown", http(r#", "credential_store": "vault""#)),
        (
            "later",
            r#"{"transport": "carrier_pigeon", "pid": 43, "started_at": 1}"#.to_owned(),
        ),
    ] {
        fs::write(servers.join(format!("{id}.json")), record).unwrap();
        let lock = open_lock(&servers.join(format!("{id}.lock"))).unwrap();
        assert!(try_lock(&lock).unwrap());
        locks.push(lock);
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
