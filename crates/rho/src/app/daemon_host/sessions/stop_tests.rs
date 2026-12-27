use std::{
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{ModelIdentity, ModelRequest},
    provider::{ModelProvider, ProviderFuture},
};
use tempfile::TempDir;
use tokio::time::{advance, sleep, Instant};

use crate::{
    app::{
        daemon_host::{
            jobs::{JobRegistry, JobStore},
            sessions::{
                background::SessionBackground,
                background_history::BackgroundHistory,
                test_sessions::{load, load_on, load_waiting_on, Load},
                Sessions,
            },
        },
        lost_work::ReadEnds,
        pull_requests::ScriptedForge,
        session_runtime::BackgroundWait,
    },
    daemon::Ending,
    tools::process::{ProcessLimits, ProcessManager},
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

// Covers: a restart or an update that ran out of time to close a session
// hands over the background task it took all the same, one the session had
// not recorded yet included, so the next daemon wakes the session for it,
// once. After a plain stop it waits for the next turn.
// Owner: daemon session teardown.
#[tokio::test]
async fn a_stop_out_of_time_hands_over_the_background_work() {
    // (how the daemon ends, whether the next one wakes the session)
    let cases = [
        (Ending::Replace, true),
        (Ending::Restart, true),
        (Ending::Stop, false),
    ];
    for (ending, wakes) in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
        let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
        let processes = ProcessManager::new(ProcessLimits::default());
        let session = load_waiting_on(&sessions, &root, |id| {
            SessionBackground::for_tests(
                id,
                BackgroundWait::HostTurns,
                Some(processes.clone()),
                /*subagents*/ None,
            )
        })
        .await;
        let history = sessions.background_history.load(&session.id);
        session.background.follow_in(history);
        processes
            .start("sleep 600".into(), root.path(), /*timeout*/ None)
            .await
            .unwrap();
        // A turn that never ends.
        let _turn = session.engine.lock().await;

        tokio::time::pause();
        // Moved by hand: the paused clock stands still while a blocking read
        // of the command's output is under way, as on Windows.
        let (drained, ()) = tokio::join!(
            sessions.stop(ending, Instant::now()),
            advance(Duration::from_secs(60)),
        );
        tokio::time::resume();

        let next = BackgroundHistory::open(home.path());
        let woken = next.sessions_with_lost_tasks();
        let inbox = next.lost(&session.id);
        let has_waking = inbox.has_waking();
        let mut batch = inbox.take();
        let told = batch.processes().len();
        inbox.commit(&mut batch);
        ReadEnds {
            processes: None,
            subagents: None,
            lost: Some(inbox),
        }
        .conversation_saved();
        let later = BackgroundHistory::open(home.path());
        let told_later = later.lost(&session.id).take().processes().len();

        assert_eq!(
            (drained, woken.len(), has_waking, told, told_later),
            (false, usize::from(wakes), wakes, 1, 0),
            "{ending:?}"
        );
        processes.shutdown().await;
    }
}

/// A provider that, as its session frees it, waits for the other session's
/// to be freed too. Counts those being freed and those that met the other.
struct FreedTogether(Arc<(Mutex<(usize, usize)>, Condvar)>);

impl ModelProvider for FreedTogether {
    fn identity(&self) -> ModelIdentity {
        ModelIdentity::new("test", "test", "model")
    }

    fn send_turn<'a>(&'a self, _request: ModelRequest<'a>) -> ProviderFuture<'a> {
        Box::pin(std::future::pending())
    }
}

impl Drop for FreedTogether {
    fn drop(&mut self) {
        let (counts, changed) = &*self.0;
        let mut counts = counts.lock().unwrap();
        counts.0 += 1;
        changed.notify_all();
        // Bounds a failure; never the way the test syncs.
        let bound = Duration::from_secs(30);
        let alone = |counts: &mut (usize, usize)| counts.0 < 2;
        let (mut counts, wait) = changed.wait_timeout_while(counts, bound, alone).unwrap();
        counts.1 += usize::from(!wait.timed_out());
    }
}

// Covers: a session slow to free, as one with a long conversation is, holds
// up no other as the daemon stops: one after another, hundreds of them
// outlast the stop's budget. All are freed before the stop returns.
// Owner: daemon session teardown.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_frees_its_sessions_side_by_side() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let freed = Arc::default();
    let mut loaded = Vec::new();
    for _ in 0..2 {
        let provider = Arc::new(FreedTogether(Arc::clone(&freed)));
        let session = load_on(&sessions, &root, Load::Saved, provider).await;
        loaded.push(Arc::downgrade(&session));
    }

    let drained = sessions.stop(Ending::Stop, Instant::now()).await;

    let left = loaded.iter().filter(|session| session.strong_count() > 0);
    assert_eq!((drained, left.count()), (true, 0));
    assert_eq!(*freed.0.lock().unwrap(), (2, 2));
}
