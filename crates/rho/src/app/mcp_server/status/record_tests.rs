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
    let running_http = running_http(dir).unwrap();
    assert_eq!(
        running_http,
        [RunningHttp {
            url: "http://127.0.0.1:8765/mcp".to_owned(),
            pid: 43,
            credential_store: Some(CredentialStoreBackend::File),
        }]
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

// Covers: the record of an HTTP server an earlier rho runs, which names no
// credential store, still reads, as does one that names a store this rho does
// not know. Owner: MCP server status records.
#[test]
fn an_http_server_whose_store_is_not_known_is_listed_without_it() {
    for credential_store in ["", r#", "credential_store": "vault""#] {
        let home = tempfile::tempdir().unwrap();
        let servers = home.path().join(SERVERS);
        fs::create_dir_all(&servers).unwrap();
        let url = "http://127.0.0.1:8765/mcp";
        let record = format!(
            r#"{{"transport": "http", "url": "{url}", "pid": 43, "started_at": 1{credential_store}}}"#
        );
        fs::write(servers.join("43.json"), record).unwrap();
        let lock = open_lock(&servers.join("43.lock")).unwrap();
        assert!(try_lock(&lock).unwrap());

        assert_eq!(
            running_http(home.path()).unwrap(),
            [RunningHttp {
                url: url.to_owned(),
                pid: 43,
                credential_store: None,
            }]
        );
    }
}
