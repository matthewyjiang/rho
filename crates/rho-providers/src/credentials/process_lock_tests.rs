use super::*;

// Covers: advice must not point at a previous owner, even during handoff.
// Owner: credential lock publication and timeout reporting.
#[test]
fn renewal_timeout_names_only_the_published_holder() {
    let home = tempfile::tempdir().unwrap();
    let path = LockPath::new(Some(home.path()), "test-account").unwrap();
    let note = open(&path.0.with_extension("owner")).unwrap();
    let holder = Holder {
        pid: 1234,
        kind: "daemon".into(),
        machine: "other-machine".into(),
        step: Step::Provider,
        since: SystemTime::UNIX_EPOCH,
    };
    serde_json::to_writer(&note, &holder).unwrap();
    assert!(path.holder().is_none());
    // The next owner has the lock but hasn't replaced the leftover note.
    note.lock().unwrap();
    let lock = open(&path.0.with_extension("lock")).unwrap();
    lock.lock().unwrap();
    assert!(path.holder().is_none());
    note.unlock().unwrap();
    let advice = LockError::timeout(RENEWAL_TIMEOUT, path.holder()).to_string();
    assert!(advice.contains("other-machine") && advice.contains("rho daemon stop"));
    drop(lock);
    let lease = path.acquire().unwrap().unwrap();
    assert!(!path.holder().unwrap().contains("keychain"));
    lease.record(Step::Keychain);
    assert!(path.holder().unwrap().contains("keychain"));
    drop(lease);
    assert!(path.holder().is_none());
}
