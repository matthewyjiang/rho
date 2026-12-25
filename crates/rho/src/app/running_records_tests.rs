use std::fs;

use pretty_assertions::assert_eq;

use super::*;

/// The records `servers` holds now, sorted; an unreadable one is `None`.
fn now(servers: &Path) -> Vec<Option<String>> {
    let mut now: Vec<_> = running::<String>(servers)
        .unwrap()
        .into_iter()
        .map(|running| running.record.ok())
        .collect();
    now.sort();
    now
}

// Covers: a server's record, which can hold secrets, must be its user's
// alone, read only while the server runs, and gone once it ended: removed by
// a clean end, by the next sweep after a kill.
// Owner: records of running servers.
#[test]
fn a_record_is_private_and_lasts_no_longer_than_its_server() {
    let root = tempfile::tempdir().unwrap();
    let servers = root.path().join("servers");
    assert_eq!(now(&servers), []);
    let registered = Registration::register(&servers, "1", &"one").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            (mode(&servers), mode(&servers.join("1.json"))),
            (0o700, 0o600)
        );
    }
    // What a kill leaves: the files, and nothing that holds the lock.
    fs::write(servers.join("2.json"), "\"two\"").unwrap();
    fs::write(servers.join("2.lock"), "").unwrap();
    // One whose record does not read runs all the same.
    fs::write(servers.join("3.json"), "{").unwrap();
    let third = open_lock(&servers.join("3.lock")).unwrap();
    assert!(try_lock(&third).unwrap());

    assert_eq!(now(&servers), [None, Some("one".to_owned())]);

    sweep(&servers);
    assert!(!servers.join("2.json").exists() && servers.join("3.json").exists());
    drop(registered);
    assert!(!servers.join("1.json").exists());
    assert_eq!(now(&servers), [None]);
}
