use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use tempfile::TempDir;
use tokio::time::{advance, sleep, Instant};

use crate::{
    app::{
        daemon_host::{
            jobs::{JobRegistry, JobStore},
            sessions::{
                test_sessions::{load, Load},
                Sessions,
            },
        },
        pull_requests::ScriptedForge,
    },
    daemon::Ending,
};

/// Whether a daemon with one session drained in time as it ended, when the
/// requests it had already read took `requests` from the stop request, and
/// the session `teardown` once it was told to stop.
async fn drained(ending: Ending, requests: Duration, teardown: Duration) -> bool {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let session = load(&sessions, &root, Load::Saved).await;
    // Held as by the session's turn, which the teardown waits for.
    let turn = session.engine.lock().await;

    let stop_requested = Instant::now();
    advance(requests).await;
    let (drained, ()) = tokio::join!(sessions.stop(ending, stop_requested), async {
        // timing-ok: tokio's paused clock (start_paused); no real wait
        sleep(teardown).await;
        drop(turn);
    });
    drained
}

// Covers: a restart whose requests under way took most of a stop's budget
// still waits for a loaded session that is only slow, so the daemon
// re-executes instead of exiting under its sessions; one stuck for longer
// ends the wait, since only exiting ends its processes. A stop keeps one
// budget from its request, which `rho daemon stop` waits out.
// Owner: daemon session teardown.
#[tokio::test(start_paused = true)]
async fn a_restart_drains_on_a_budget_of_its_own() {
    let requests = Duration::from_millis(3_700);
    let (quick, slow, stuck) = (
        Duration::from_secs(1),
        Duration::from_secs(7),
        Duration::from_secs(60),
    );
    // (how the daemon ends, how long its session takes to tear down,
    // whether it drained)
    let cases = [
        (Ending::Restart, slow, true),
        (Ending::Restart, stuck, false),
        (Ending::Stop, quick, false),
        (Ending::Replace, quick, false),
    ];
    let mut outcomes = Vec::new();
    for (ending, teardown, _) in cases {
        outcomes.push((ending, teardown, drained(ending, requests, teardown).await));
    }

    assert_eq!(outcomes, cases);
}
