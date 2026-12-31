use rho_sessions::tools::process::{helper::fixture::Run, State};
use std::{fs, time::Duration};

// Covers: a command of a session the daemon can't open is stopped as if no
// daemon ran. One too old to know of helpers doesn't count.
// Owner: process helper supervision.
#[tokio::test]
async fn a_running_daemon_keeps_a_command_nobody_connects_to() {
    use rho_daemon_link::daemon::{acquire_lock, DaemonPaths};
    for (version, state) in [
        (env!("CARGO_PKG_VERSION"), State::Exited),
        ("0.0.1", State::Terminated),
    ] {
        let (run, daemon) = Run::offline(rho_daemon_link::daemon::runs_for);
        let home = run.home();
        let paths = DaemonPaths::resolve(&home, |_| None).unwrap();
        let _lock = acquire_lock(&paths).unwrap();
        let record = serde_json::json!({
            "pid": 1, "version": version, "protocol": rho_protocol::PROTOCOL_VERSION,
            "started_at": 0, "socket": "",
        });
        fs::write(&paths.info_file, record.to_string()).unwrap();
        drop(daemon);
        // timing-ok: the limit has to pass several times
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(run.finish_offline().await, state, "{version}");
    }
}
