use std::net::SocketAddr;

use pretty_assertions::assert_eq;
use rho_providers::credentials::{
    CredentialStore as _,
    CredentialStoreBackend::{self, File, Os},
};

use super::{record, recorded, running, withdraw, Listener, OpenedOnUse, Recorded, Recording};

/// Where the first bridge here listens.
fn overlay() -> SocketAddr {
    SocketAddr::from(([100, 101, 102, 103], 8766))
}

/// Where a second bridge listens.
fn loopback() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8766))
}

/// A bridge running as `pid` on `backend`'s store, started fresh rather
/// than as an upgrade.
fn fresh(backend: CredentialStoreBackend, pid: u32) -> Recording {
    Recording {
        backend,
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

/// Writes the record `json` as a bridge would have.
fn write_record(dir: &std::path::Path, json: String) {
    std::fs::write(dir.join("bridge-store.json"), json).unwrap();
}

// Covers: the daemon reads no store before a bridge recorded one, and
// none once the bridges that recorded it stopped; a running bridge's
// store is kept by a later bridge on the same store, which adds where it
// listens, and a later bridge on another store is refused, leaving it,
// unless it upgrades in place of that one; a damaged record is refused
// rather than read as some store.
// Owner: daemon_http::bridge_store.
#[test]
fn the_daemon_reads_the_store_only_a_running_bridge_recorded() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path();
    let before = running(dir).unwrap();

    let stopped = exited_pid();
    record(dir, fresh(Os, stopped), &[overlay()]).unwrap();
    let after_it_stopped = running(dir).unwrap();

    // This test's own process stands for a bridge that runs.
    let live = std::process::id();
    record(dir, fresh(File, live), &[overlay()]).unwrap();
    // Another bridge, starting while that one runs, and since exited.
    let another = exited_pid();
    record(dir, fresh(File, another), &[loopback()]).unwrap();
    let kept = recorded(dir).unwrap();
    let other_store = record(dir, fresh(Os, another), &[loopback()]);
    assert_eq!(
        (
            before,
            after_it_stopped,
            &kept,
            recorded(dir).unwrap().as_ref()
        ),
        (
            None,
            None,
            &Some(Recorded {
                backend: File,
                earlier: None,
                listening: vec![
                    Listener {
                        pid: live,
                        address: overlay()
                    },
                    Listener {
                        pid: another,
                        address: loopback()
                    },
                ],
            }),
            kept.as_ref(),
        )
    );
    assert!(other_store.is_err());

    // The upgrade of the running bridge, which has not exited yet.
    let upgrade = Recording {
        predecessor: Some(live),
        ..fresh(Os, another)
    };
    record(dir, upgrade, &[overlay()]).unwrap();
    assert_eq!(
        recorded(dir).unwrap(),
        Some(Recorded {
            backend: Os,
            earlier: None,
            listening: vec![Listener {
                pid: another,
                address: overlay()
            }],
        })
    );

    write_record(
        dir,
        format!(r#"{{"credential_store":"vault","pid":{live}}}"#),
    );
    assert!(recorded(dir).is_err());
}

// Covers: whoever reads the record while a bridge writes it finds the old one
// or the new, never a file in use or none, as setup run again did on Windows.
// Owner: daemon_http::bridge_store.
#[test]
fn a_record_being_replaced_is_read_whole() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path();
    let live = std::process::id();
    let write = |address| record(dir, fresh(File, live), &[address]);
    let holding = |address| Recorded {
        backend: File,
        earlier: None,
        listening: vec![Listener { pid: live, address }],
    };
    let whole = [holding(overlay()), holding(loopback())];
    write(overlay()).unwrap();

    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            for _ in 0..100 {
                write(loopback()).unwrap();
                write(overlay()).unwrap();
            }
        });
        while !writer.is_finished() {
            let read = recorded(dir);
            assert!(
                matches!(&read, Ok(Some(read)) if whole.contains(read)),
                "{read:?}"
            );
        }
    });
}

// Covers: the record runs, and serves where each bridge listens, while
// any bridge it lists runs, the first one to record it or a later one,
// whose store a bridge on another store cannot replace; a bridge an
// earlier rho started, which named no address, serves anywhere while it
// runs, and a later bridge that joins it records itself beside it.
// Owner: daemon_http::bridge_store.
#[test]
fn a_bridge_serves_where_it_recorded_while_it_runs() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path();
    let (live, stopped) = (std::process::id(), exited_pid());

    // The first bridge stopped; a later one, this test, still runs.
    write_record(
        dir,
        format!(
            r#"{{"credential_store":"file","pid":{stopped},"listening":[{{"pid":{stopped},"address":"{}"}},{{"pid":{live},"address":"{}"}}]}}"#,
            overlay(),
            loopback()
        ),
    );
    let later = running(dir).unwrap().unwrap();
    let other_store = record(dir, fresh(Os, exited_pid()), &[overlay()]);

    write_record(
        dir,
        format!(r#"{{"credential_store":"file","pid":{live}}}"#),
    );
    let joining = exited_pid();
    record(dir, fresh(File, joining), &[loopback()]).unwrap();
    let earlier = recorded(dir).unwrap().unwrap();

    assert_eq!(
        (
            later.serving(loopback()),
            later.serving(overlay()),
            other_store.is_err(),
            &earlier,
            earlier.serving(overlay()),
        ),
        (
            Some(live),
            None,
            true,
            &Recorded {
                backend: File,
                earlier: Some(live),
                listening: vec![Listener {
                    pid: joining,
                    address: loopback()
                }],
            },
            Some(live)
        )
    );
}

// Covers: where other machines reach a bridge started by hand, as on
// Windows, where no setup records it: the first address off loopback that
// a running bridge recorded. A bridge on loopback alone, one that stopped,
// and an earlier rho's, which named no address, reach no other machine.
// Owner: daemon_http::bridge_store.
#[test]
fn other_machines_reach_a_running_bridge_off_loopback() {
    let (live, stopped) = (std::process::id(), exited_pid());
    let listening = |listeners: &[(u32, SocketAddr)]| Recorded {
        backend: File,
        earlier: None,
        listening: listeners
            .iter()
            .map(|&(pid, address)| Listener { pid, address })
            .collect(),
    };
    let cases = [
        listening(&[(live, loopback())]),
        listening(&[(live, "[::ffff:127.0.0.1]:8766".parse().unwrap())]),
        listening(&[(stopped, overlay()), (live, loopback())]),
        listening(&[(live, loopback()), (live, overlay())]),
        Recorded {
            backend: File,
            earlier: Some(live),
            listening: Vec::new(),
        },
    ];
    assert_eq!(
        cases.map(|recorded| recorded.reachable()),
        [None, None, None, Some(overlay()), None]
    );
}

// Covers: a daemon that recorded the addresses it listens on, all of them,
// takes them back while it runs on, as before a restart that keeps its pid:
// no bridge runs then, but the store it read stays named for the links kept
// there. Another bridge's record stands, and one that recorded nothing
// takes nothing back.
// Owner: daemon_http::bridge_store.
#[test]
fn a_daemon_takes_back_only_its_own_addresses() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path();
    let daemon = std::process::id();
    withdraw(dir, daemon).unwrap();
    assert_eq!(recorded(dir).unwrap(), None);

    record(dir, fresh(File, daemon), &[overlay(), loopback()]).unwrap();
    let listening = running(dir)
        .unwrap()
        .map(|bridges| [overlay(), loopback()].map(|address| bridges.listening_on(address)));
    assert_eq!(listening, Some([Some(daemon); 2]));

    withdraw(dir, daemon).unwrap();
    let left = recorded(dir).unwrap().map(|recorded| recorded.backend);
    assert_eq!((running(dir).unwrap(), left), (None, Some(File)));

    record(dir, fresh(File, daemon), &[overlay()]).unwrap();
    withdraw(dir, exited_pid()).unwrap();
    assert!(running(dir).unwrap().is_some());
}

// Covers: a store that cannot be opened when a daemon starts to listen fails
// what asks it, and answers once it can be, without another start.
// Owner: bridge_store's `OpenedOnUse`.
#[test]
fn a_store_that_could_not_be_opened_is_tried_again() {
    let home = tempfile::tempdir().unwrap();
    let in_its_place = home.path().join("credentials");
    std::fs::write(&in_its_place, "").unwrap();
    let store = OpenedOnUse::new(home.path().to_owned(), File);
    assert!(store.get_secret_fresh("tokens").is_err());

    std::fs::remove_file(&in_its_place).unwrap();
    assert_eq!(store.get_secret_fresh("tokens").unwrap(), None);
}
