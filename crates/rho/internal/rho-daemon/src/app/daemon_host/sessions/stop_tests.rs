use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use tempfile::TempDir;
use tokio::time::{advance, sleep, Instant};

use super::DRAIN_TIMEOUT;
use crate::app::daemon_host::{
    jobs::{JobRegistry, JobState, JobStore, TurnEnd},
    sessions::{
        background::SessionBackground,
        background_history::{tests::hang_save, BackgroundHistory},
        pull_request_wake::TEST_PULL_REQUEST,
        test_sessions::{load, load_waiting_on, Load, TEST_BUDGET},
        Sessions,
    },
};
use rho_daemon_link::daemon::Ending;
use rho_pull_requests::{LinkOrigin, PullRequests, ScriptedForge};
use rho_sessions::{
    app::{lost_work::ReadEnds, result_delivery::SavedResults, session_runtime::BackgroundWait},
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
            workflows: None,
            lost: Some(inbox),
            triggers: None,
        }
        .conversation_saved(SavedResults::All);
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

// Covers: a stop whose time is up still waits for the disk to have the records,
// as a request that links a pull request does, or leaves a turn it interrupted
// recorded as under way, or a link it told of to no one.
// Owner: daemon session teardown.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_waits_for_no_disk_past_its_time() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let forge = ScriptedForge::new();
    forge.set_open(TEST_PULL_REQUEST, &[], &[]);
    let sessions = Sessions::new(Arc::clone(&jobs), home.path(), forge);
    let session = load(&sessions, &root, Load::Busy).await;
    jobs.all_saved();
    let pull_requests = sessions.pull_requests.service().clone();
    let (mut saves, disk) = pull_requests.hold_next_save();
    let inbox = sessions.pull_requests.inbox(&session.id, root.path());
    let links = async move { inbox.link(TEST_PULL_REQUEST, LinkOrigin::User, 1).await };
    let linked = tokio::spawn(links);
    saves.recv().await.unwrap();
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new(held);
    jobs.on_flush(move || {
        let _ = held.lock().unwrap().recv();
    });

    let stop = sessions.stop(Ending::Stop, Instant::now() - DRAIN_TIMEOUT);
    let stopped = tokio::time::timeout(TEST_BUDGET, stop).await;
    let linked = tokio::time::timeout(TEST_BUDGET, linked).await;
    let found = JobStore::open(home.path()).unwrap().load().unwrap();
    let next = PullRequests::open(&home.path().join("daemon"), ScriptedForge::new());
    drop((release, disk));

    assert!(stopped.is_ok(), "it waits for the disk");
    linked.expect("it waits for the disk").unwrap().unwrap();
    assert!(next.standing(&session.id).unmerged, "it is linked");
    let states: Vec<_> = found.into_iter().map(|job| job.state).collect();
    assert_eq!(states, [JobState::Ended(TurnEnd::Interrupted)]);
}

// Covers: one session's background work that hangs on the disk keeps a stop
// from ending at its limit, whether the session could be torn down by then or
// not: `rho daemon stop` gives up on a daemon that never exits.
// Owner: daemon session teardown.
#[tokio::test]
async fn a_background_record_that_hangs_holds_up_no_stop() {
    // Whether the session's turn never ends.
    for stuck in [false, true] {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
        let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
        let session = load(&sessions, &root, Load::Saved).await;
        let history = sessions.background_history.load(&session.id);
        session.background.follow_in(history);
        let turn = match stuck {
            true => Some(session.engine.lock().await),
            false => None,
        };
        let (release, save) = hang_save(&sessions.background_history, &session.id);

        let left = Duration::from_millis(200);
        let asked = Instant::now() - (DRAIN_TIMEOUT - left);
        let drained = sessions.stop(Ending::Replace, asked).await;
        drop(release);
        let ended_first = save.join().unwrap();
        drop(turn);

        assert_eq!((drained, ended_first), (false, true), "turn stuck: {stuck}");
    }
}
