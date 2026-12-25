use pretty_assertions::assert_eq;

use super::{change, parse, read, ListenAddress, ListenRecord, Serves, Unread, Version};
use crate::app::mcp_server::Settings;
use rho_protocol::ClientEnvironment;
use rho_providers::credentials::CredentialStoreBackend;

// Covers: a record is read whole, with the daemon's own store and
// environment left to it where it names none, and no record is no error.
// Owner: daemon_listen::record.
#[test]
fn a_record_says_where_to_listen_and_what_to_serve() {
    let state = tempfile::tempdir().unwrap();
    assert!(matches!(read(state.path()), Ok(None)));

    let record = parse(
        br#"{
            "version": 2,
            "credential_store": "file",
            "mcp": {"name": "rho-desk", "max_sessions": 3},
            "addresses": [
                {"address": "100.64.0.1:8766", "serves": "bridge"},
                {
                    "address": "127.0.0.1:8765",
                    "serves": "both",
                    "url": "wss://rho.example.com",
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
            version: Version,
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
                    url: None,
                    allowed_hosts: Vec::new(),
                    allowed_origins: Vec::new(),
                    environment: None,
                },
                ListenAddress {
                    address: "127.0.0.1:8765".parse().unwrap(),
                    serves: Serves::Both,
                    url: Some("wss://rho.example.com/ws".parse().unwrap()),
                    allowed_hosts: vec!["rho.example.com".to_owned()],
                    allowed_origins: vec!["https://ui.example.com".to_owned()],
                    environment: Some(ClientEnvironment::from_iter([(
                        "PATH".to_owned(),
                        "/bin".to_owned()
                    )])),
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
            r#"{{"version": 2, "addresses": [{{"address": "127.0.0.1:1", "serves": "bridge"{rest}}}]}}"#
        )
    };
    for malformed in [
        r#"{"version": 2, "addresses": [], "sEcret": 1}"#.to_owned(),
        r#"{"version": 2, "credential_store": "sEcret", "addresses": []}"#.to_owned(),
        r#"{"version": 2, "mcp": {"sEcret": 1}, "addresses": []}"#.to_owned(),
        r#"{"version": 2, "mcp": {"name": " "}, "addresses": []}"#.to_owned(),
        r#"{"version": 2}"#.to_owned(),
        r#"{"addresses": []}"#.to_owned(),
        r#"{"version": 0, "addresses": []}"#.to_owned(),
        r#"{"version": 1, "addresses": []}"#.to_owned(),
        r#"{"version": "sEcret", "addresses": []}"#.to_owned(),
        entry(r#", "sEcret": true"#),
        entry(r#", "url": "wss://sEcret@rho.example.com""#),
        entry(r#", "environment": "sEcret""#),
        entry(r#", "environment": {"TOKEN": "sEcret""#),
        entry("").replace("bridge", "sEcret"),
        entry("").replace("127.0.0.1:1", "sEcret"),
    ] {
        let refused = parse(malformed.as_bytes()).unwrap_err();
        assert!(matches!(refused, Unread::Malformed { .. }), "{malformed}");
        assert!(!refused.to_string().contains("sEcret"), "{refused}");
    }
    let later = parse(br#"{"version": 3, "listeners": {}}"#).unwrap_err();
    assert!(matches!(later, Unread::Newer), "{later}");
}

// Covers: a change is saved whole, for this user alone, without the trust in
// projects' code and the session of whoever made it, and under a lock no
// other process gets meanwhile, so no change is lost to another; one that
// leaves no record deletes it.
// Owner: daemon_listen::record.
#[test]
fn a_change_is_saved_whole_under_one_lock() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("daemon");
    let variables = |names: &[&str]| {
        let variables = names
            .iter()
            .map(|name| ((*name).to_owned(), "1".to_owned()));
        Some(variables.collect::<ClientEnvironment>())
    };
    let listening = |environment| ListenRecord {
        credential_store: Some(CredentialStoreBackend::File),
        mcp: Settings {
            max_watches: Some(3),
            ..Settings::default()
        },
        addresses: vec![ListenAddress {
            address: "127.0.0.1:8766".parse().unwrap(),
            serves: Serves::Both,
            url: Some("wss://rho.example.com/ws".parse().unwrap()),
            allowed_hosts: vec!["rho.example.com".to_owned()],
            allowed_origins: Vec::new(),
            environment,
        }],
        ..ListenRecord::default()
    };
    let another_gets_the_lock = || {
        let lock = std::fs::File::open(state.join("network.lock")).unwrap();
        fs2::FileExt::try_lock_exclusive(&lock).is_ok()
    };

    let locked = change(&state, |record| {
        assert_eq!(*record, None);
        *record = Some(listening(variables(&[
            "PATH",
            "RHO_TRUST_PROJECT_HOOKS",
            "RHO_SESSION_ID",
        ])));
        Ok(!another_gets_the_lock())
    })
    .unwrap();

    assert!(locked);
    assert!(another_gets_the_lock());
    assert_eq!(read(&state).unwrap(), Some(listening(variables(&["PATH"]))));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let file = std::fs::metadata(state.join("network.json")).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }

    change(&state, |record| {
        *record = None;
        Ok(())
    })
    .unwrap();
    assert!(!state.join("network.json").exists());
}

// Covers: a change that fails, or would save what does not read back, leaves
// the record as it was.
// Owner: daemon_listen::record.
#[test]
fn a_change_that_fails_saves_nothing() {
    let state = tempfile::tempdir().unwrap();
    change(state.path(), |record| {
        *record = Some(ListenRecord::default());
        Ok(())
    })
    .unwrap();
    let saved = || std::fs::read(state.path().join("network.json")).unwrap();
    let before = saved();

    let failed = change(state.path(), |record| {
        *record = None;
        anyhow::bail!("no")
    });
    let unreadable = change(state.path(), |record| {
        record.as_mut().unwrap().mcp.name = Some(String::new());
        Ok(())
    });

    let failed: anyhow::Result<()> = failed;
    assert_eq!(failed.unwrap_err().to_string(), "no");
    assert!(unreadable.is_err());
    assert_eq!(saved(), before);
}
