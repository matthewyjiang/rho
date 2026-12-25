use std::{
    sync::mpsc,
    thread,
    time::{Duration, SystemTime},
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{
    clear_stop, mark_ending, mark_stopped, mark_stopped_by_rho,
    stop_marker::stopped_by_person_since, wait_for_turn_observing, Turn,
};
use crate::daemon::{lock, DaemonPaths};

// Covers: the service's process must wait while another daemon runs and take
// over once it ended, but stay stopped when that one was asked to stop.
// Owner: rho's own service, whose turn it is.
#[test]
fn the_services_process_takes_over_unless_the_daemon_was_stopped() {
    let root = TempDir::new().unwrap();
    let paths = DaemonPaths::resolve(root.path(), |_| None).unwrap();
    for stopped in [false, true] {
        let running = lock::acquire(&paths).unwrap();
        clear_stop(&paths).unwrap();
        let (held, found_held) = mpsc::channel();
        let turn = thread::scope(|scope| {
            let paths = &paths;
            let waiting = scope.spawn(move || {
                let started = SystemTime::now();
                wait_for_turn_observing(
                    paths,
                    started,
                    /*login*/ None,
                    || held.send(()).unwrap(),
                )
                .unwrap()
            });
            found_held.recv().unwrap();
            if stopped {
                mark_stopped(paths);
            }
            drop(running);
            waiting.join().unwrap()
        });
        assert_eq!(matches!(turn, Turn::StayStopped), stopped, "{turn:?}");
    }
}

// Covers: `rho daemon stop` right after `service on` must win even when the
// daemon ends before the service's process comes to wait for it, while a stop
// from before that process started, or one a clock that lost time puts in the
// future, must not keep rho from starting at boot. Where the manager starts a
// stopped daemon every minute, a stop holds for the whole login.
// Owner: rho's own service, whose turn it is.
#[test]
fn a_free_lock_is_taken_unless_the_daemon_was_stopped_since_the_process_started() {
    let root = TempDir::new().unwrap();
    let paths = DaemonPaths::resolve(root.path(), |_| None).unwrap();
    let hour = Duration::from_secs(3600);
    let millis = |at: SystemTime| {
        at.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    };
    let now = SystemTime::now();
    paths.prepare_state_dir().unwrap();
    let login = now - 3 * hour;
    for (name, stopped, login, stays_stopped) in [
        ("before the start", now - 2 * hour, None, false),
        ("since the start", now - hour / 2, None, true),
        ("in the future", now + hour, None, false),
        ("before the login", now - 4 * hour, Some(login), false),
        ("since the login", now - 2 * hour, Some(login), true),
        ("in the login's future", now + hour, Some(login), false),
    ] {
        std::fs::write(paths.stop_marker(), millis(stopped).to_string()).unwrap();

        let turn = wait_for_turn_observing(&paths, now - hour, login, || {}).unwrap();

        assert_eq!(matches!(turn, Turn::StayStopped), stays_stopped, "{name}");
    }
}

// Covers: a server beside the daemon starts it again after an update stopped
// it for a moment, but not after a person did, also once the daemon noted its
// own end over what the one who asked had noted.
// Owner: what keeps a stopped daemon stopped.
#[test]
fn only_a_persons_stop_holds_for_the_servers_beside_the_daemon() {
    let root = TempDir::new().unwrap();
    let paths = DaemonPaths::resolve(root.path(), |_| None).unwrap();
    paths.prepare_state_dir().unwrap();
    let since = SystemTime::now() - Duration::from_secs(3600);
    assert!(!stopped_by_person_since(&paths, since), "none stopped");
    type Ask = fn(&DaemonPaths);
    for (who, ask, holds) in [
        ("a person", mark_stopped as Ask, true),
        ("an update", mark_stopped_by_rho, false),
        ("a signal", |_| {}, true),
    ] {
        clear_stop(&paths).unwrap();
        ask(&paths);
        mark_ending(&paths);
        assert_eq!(stopped_by_person_since(&paths, since), holds, "{who}");
    }
}
