use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::PushEnvironment;
use rho_providers::credentials::{CredentialStore, FileCredentialStore};
use tempfile::TempDir;

use crate::app::{
    daemon_host::{
        jobs::{JobRegistry, JobStore},
        sessions::Sessions,
    },
    daemon_http::devices,
    pull_requests::ScriptedForge,
};

/// The device names the daemon's pushes would go to now.
fn pushed_to(sessions: &Sessions) -> Vec<String> {
    let mut devices: Vec<String> = sessions
        .push_context()
        .targets()
        .unwrap()
        .into_iter()
        .map(|target| target.device)
        .collect();
    devices.sort();
    devices
}

// Covers: the daemon's pushes go to the devices registered in the store
// the running bridge reads its tokens from, where `rho/device/push/register`
// put them, never the daemon's own store, which an auto-started daemon may
// not share with the bridge (#1779): none while no bridge has recorded its
// store, and the bridge's once one has.
// Owner: daemon push wiring.
#[test]
fn pushes_go_to_the_devices_registered_in_the_bridges_store() {
    let home = TempDir::new().unwrap();
    let jobs = Arc::new(JobRegistry::open(
        JobStore::open_for_tests(home.path()).unwrap(),
    ));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    // The bridge's store: the file store of the rho home it serves, which
    // this test's process does not select for itself.
    let bridge = FileCredentialStore::with_rho_home(home.path()).unwrap();
    bridge
        .set_secret(
            "daemon-http-tokens",
            r#"{"tokens":[{"name":"phone","sha256":"00"}]}"#,
        )
        .unwrap();
    devices::register_push(
        &bridge,
        "phone",
        "apns-1".to_owned(),
        PushEnvironment::Sandbox,
        "QxDul9iMwfCIpVdsd6sM9cOseX89lROcbIS1QpxZZio".to_owned(),
    )
    .unwrap();
    let before = pushed_to(&sessions);

    // What `rho daemon serve` records as it starts on the file store, with
    // this test standing for the running bridge.
    let state_dir = crate::daemon::state_dir(home.path());
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::write(
        state_dir.join("bridge-store.json"),
        format!(
            r#"{{"credential_store":"file","pid":{}}}"#,
            std::process::id()
        ),
    )
    .unwrap();

    assert_eq!(
        (before, pushed_to(&sessions)),
        (Vec::<String>::new(), vec!["phone".to_owned()])
    );
}
