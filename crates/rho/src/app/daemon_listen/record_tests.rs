use pretty_assertions::assert_eq;

use super::{parse, read, ListenAddress, ListenRecord, Serves, Unread};
use crate::app::mcp_server::Settings;
use rho_protocol::ClientEnvironment;
use rho_providers::credentials::CredentialStoreBackend;

// Covers: a record is read whole, with the daemon's own store and
// environment left to it where it names none, and no record is no error.
// Owner: daemon_listen::record.
#[test]
fn a_record_says_where_to_listen_and_what_to_serve() {
    let state = tempfile::tempdir().unwrap();
    assert!(matches!(super::record(&read(state.path())), Ok(None)));

    let record = parse(
        br#"{
            "version": 1,
            "credential_store": "file",
            "mcp": {"name": "rho-desk", "max_sessions": 3},
            "addresses": [
                {"address": "100.64.0.1:8766", "serves": "bridge"},
                {
                    "address": "127.0.0.1:8765",
                    "serves": "both",
                    "allowed_hosts": ["rho.example.com"],
                    "allowed_origins": ["https://ui.example.com"],
                    "environment": {"PATH": "/bin"}
                }
            ]
        }"#,
    )
    .unwrap();
    assert_eq!(
        record,
        ListenRecord {
            _version: 1,
            credential_store: Some(CredentialStoreBackend::File),
            mcp: Settings {
                name: Some("rho-desk".to_owned()),
                max_sessions: Some(3),
                ..Settings::default()
            },
            addresses: vec![
                ListenAddress {
                    address: "100.64.0.1:8766".parse().unwrap(),
                    serves: Serves::Bridge,
                    allowed_hosts: Vec::new(),
                    allowed_origins: Vec::new(),
                    environment: None,
                    url: None,
                },
                ListenAddress {
                    address: "127.0.0.1:8765".parse().unwrap(),
                    serves: Serves::Both,
                    allowed_hosts: vec!["rho.example.com".to_owned()],
                    allowed_origins: vec!["https://ui.example.com".to_owned()],
                    environment: Some(ClientEnvironment::from_iter([(
                        "PATH".to_owned(),
                        "/bin".to_owned()
                    )])),
                    url: None,
                },
            ],
        }
    );
}

// Covers: a record this rho does not wholly understand is refused, one of
// a later version as that whatever else it holds, and the reason,
// which the status shows any client, quotes nothing of it.
// Owner: daemon_listen::record.
#[test]
fn a_record_not_understood_is_refused_without_quoting_it() {
    let entry = |rest: &str| {
        format!(
            r#"{{"version": 1, "addresses": [{{"address": "127.0.0.1:1", "serves": "bridge"{rest}}}]}}"#
        )
    };
    for malformed in [
        r#"{"version": 1, "addresses": [], "sEcret": 1}"#.to_owned(),
        r#"{"version": 1, "credential_store": "sEcret", "addresses": []}"#.to_owned(),
        r#"{"version": 1, "mcp": {"sEcret": 1}, "addresses": []}"#.to_owned(),
        r#"{"version": 1, "mcp": {"name": " "}, "addresses": []}"#.to_owned(),
        r#"{"version": 1}"#.to_owned(),
        r#"{"addresses": []}"#.to_owned(),
        r#"{"version": 0, "addresses": []}"#.to_owned(),
        r#"{"version": "sEcret", "addresses": []}"#.to_owned(),
        entry(r#", "sEcret": true"#),
        entry(r#", "environment": "sEcret""#),
        entry(r#", "environment": {"TOKEN": "sEcret""#),
        entry("").replace("bridge", "sEcret"),
        entry("").replace("127.0.0.1:1", "sEcret"),
    ] {
        let refused = parse(malformed.as_bytes()).unwrap_err();
        assert!(matches!(refused, Unread::Malformed { .. }), "{malformed}");
        assert!(!refused.to_string().contains("sEcret"), "{refused}");
    }
    let later = parse(br#"{"version": 2, "listeners": {}}"#).unwrap_err();
    assert!(matches!(later, Unread::Newer), "{later}");
}

// Covers: what the bridge serves is replaced and removed beside the MCP
// server, which keeps its address, settings and store; an address the other
// has is refused; and without one left there is no file.
// Owner: daemon_listen::record.
#[test]
fn one_service_changes_beside_the_other() {
    let state = tempfile::tempdir().unwrap();
    let on = |address: &str, serves| ListenAddress {
        address: address.parse().unwrap(),
        serves,
        allowed_hosts: vec!["lab".to_owned()],
        allowed_origins: Vec::new(),
        environment: None,
        url: Some("wss://lab.example.com/ws".to_owned()),
    };
    let (bridge, mcp) = (Serves::Bridge, Serves::Mcp);
    let (file, os) = (CredentialStoreBackend::File, CredentialStoreBackend::Os);
    let mut record = ListenRecord::load(state.path()).unwrap();
    record.mcp.name = Some("hub".to_owned());
    record
        .replace(mcp, Some(on("10.0.0.1:8765", mcp)), Some(file))
        .unwrap();
    record
        .replace(bridge, Some(on("10.0.0.1:8766", bridge)), Some(os))
        .unwrap();
    record
        .replace(bridge, Some(on("10.0.0.1:9000", bridge)), Some(os))
        .unwrap();
    record.save(state.path()).unwrap();

    let mut record = ListenRecord::load(state.path()).unwrap();
    assert_eq!(
        record,
        ListenRecord {
            _version: 1,
            credential_store: Some(file),
            mcp: Settings {
                name: Some("hub".to_owned()),
                ..Settings::default()
            },
            addresses: vec![on("10.0.0.1:8765", mcp), on("10.0.0.1:9000", bridge)],
        }
    );
    let taken = Some(on("10.0.0.1:8765", bridge));
    assert!(record
        .replace(bridge, taken, /*credential_store*/ None)
        .is_err());

    record
        .replace(mcp, /*new*/ None, /*credential_store*/ None)
        .unwrap();
    record.save(state.path()).unwrap();
    assert_eq!(read(state.path()), Ok(None));
}
