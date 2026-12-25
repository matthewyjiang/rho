use std::{
    sync::mpsc,
    thread,
    time::{Duration, SystemTime},
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{clear_stop, mark_stopped, wait_for_turn_observing, Turn};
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
                wait_for_turn_observing(paths, SystemTime::now(), || held.send(()).unwrap())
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
// future, must not keep rho from starting at boot.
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
    for (name, stopped, stays_stopped) in [
        ("before the start", now - 2 * hour, false),
        ("since the start", now - hour / 2, true),
        ("in the future", now + hour, false),
    ] {
        std::fs::write(paths.stop_marker(), millis(stopped).to_string()).unwrap();

        let turn = wait_for_turn_observing(&paths, now - hour, || {}).unwrap();

        assert_eq!(matches!(turn, Turn::StayStopped), stays_stopped, "{name}");
    }
}
