use pretty_assertions::assert_eq;
use rho_providers::credentials::CredentialStoreBackend::{File, Os};

use super::{record, recorded, running, Recorded, Recording};

/// A bridge running as `pid`, started fresh rather than as an upgrade.
fn fresh(pid: u32) -> Recording {
    Recording {
        pid,
        predecessor: None,
    }
}

/// The pid of a process that ran and exited.
fn exited_pid() -> u32 {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

// Covers: the daemon reads no store before a bridge recorded one, and
// none once the bridge that recorded it stopped; a running bridge's
// record is kept by a later bridge on the same store, and a later bridge
// on another store is refused, leaving it, unless it upgrades in place of
// that one; a damaged record is refused rather than read as some store.
// Owner: daemon_http::bridge_store.
#[test]
fn the_daemon_reads_the_store_only_a_running_bridge_recorded() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path();
    let before = running(dir).unwrap();

    let stopped = exited_pid();
    record(dir, Os, fresh(stopped)).unwrap();
    let after_it_stopped = running(dir).unwrap();

    // This test's own process stands for a bridge that runs.
    let live = std::process::id();
    record(dir, File, fresh(live)).unwrap();
    // Another bridge, starting while that one runs.
    let another = exited_pid();
    record(dir, File, fresh(another)).unwrap();
    let kept = recorded(dir).unwrap();
    let other_store = record(dir, Os, fresh(another));
    assert_eq!(
        (before, after_it_stopped, kept, recorded(dir).unwrap()),
        (
            None,
            None,
            Some(Recorded {
                backend: File,
                pid: live
            }),
            kept
        )
    );
    assert!(other_store.is_err());

    // The upgrade of the running bridge, which has not exited yet.
    let upgrade = Recording {
        pid: another,
        predecessor: Some(live),
    };
    record(dir, Os, upgrade).unwrap();
    assert_eq!(
        recorded(dir).unwrap(),
        Some(Recorded {
            backend: Os,
            pid: another
        })
    );

    std::fs::write(
        dir.join("bridge-store.json"),
        format!(r#"{{"credential_store":"vault","pid":{live}}}"#),
    )
    .unwrap();
    assert!(recorded(dir).is_err());
}
