use pretty_assertions::assert_eq;
use tokio::sync::mpsc;

use super::*;
use crate::process_tree::process_is_running;

const LIMITS: RunLimits = RunLimits {
    deadline: Duration::from_secs(60),
    output_max_bytes: 1024,
};

// Covers: stopping all runs ends one whose caller still waits, returns only
// once that run is over, kills what it started, and lets no new one start.
// Owner: program runner
#[tokio::test]
async fn stopping_all_runs_leaves_nothing_behind() {
    let sleeper = || {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 300 & echo $!; wait"]);
        command
    };
    let runs = Runs::default();
    let (sender, mut printed) = mpsc::unbounded_channel();
    let on_printed = |piece: &[u8]| sender.send(piece.to_vec()).unwrap();
    let stop = async {
        let mut pid = Vec::new();
        while !pid.ends_with(b"\n") {
            pid.extend(printed.recv().await.unwrap());
        }
        runs.stop().await;
        let pid: i32 = String::from_utf8(pid).unwrap().trim().parse().unwrap();
        (pid, runs.0.borrow().under_way)
    };
    let (ended, (pid, under_way)) = tokio::join!(runs.run(sleeper(), LIMITS, 0, on_printed), stop);
    assert!(matches!(ended, Err(RunFailure::Restarting)), "{ended:?}");
    assert_eq!(under_way, 0);
    let gone = async {
        while process_is_running(pid) {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), gone)
        .await
        .expect("what the program started outlived it");

    let refused = runs.run(sleeper(), LIMITS, 0, |_| ()).await;
    assert!(
        matches!(refused, Err(RunFailure::Restarting)),
        "{refused:?}"
    );
}
