use std::{sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{BackgroundItem, BackgroundStatus};
use rho_sdk::SessionId;
use rho_tools::cancellation::RunCancellation;
use tempfile::TempDir;
use tokio::sync::watch;

use super::SessionBackground;
use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore},
    sessions::{
        background_history::{tests::hang_save, BackgroundHistory},
        test_sessions::{load, Load, TEST_BUDGET},
        Sessions,
    },
};
use rho_other_agents::subagent::{RunState, RunStatus};
use rho_pull_requests::ScriptedForge;
use rho_sessions::{
    app::{
        agent_executor::AgentRunHandle, session_runtime::BackgroundWait,
        subagent_manager::SubagentManager, subagent_pool::SubagentPool,
    },
    tools::process::{ProcessLimits, ProcessManager, State},
};

/// Bounds each poll's wait for the process to exit; never the way the test
/// syncs, as the poll returns once it exits.
const EXIT_TRIPWIRE: Duration = Duration::from_secs(60);

// Covers: a process whose exit the session's model took with a poll, before
// the background watcher looked, as a poll waiting on the exit does, is
// still recorded as ended: the record reads the work the tools keep, not
// the pending work clients see, which no longer lists it.
// Owner: daemon background watcher.
#[tokio::test]
async fn an_end_a_poll_took_first_is_still_recorded() {
    let home = TempDir::new().unwrap();
    let session = SessionId::new();
    let processes = ProcessManager::new(ProcessLimits::default());
    let background = SessionBackground::for_tests(
        session.as_str(),
        BackgroundWait::HostTurns,
        Some(processes.clone()),
        /*subagents*/ None,
    );
    let started = processes
        .start("exit 0".into(), std::path::Path::new("."), None)
        .await
        .unwrap();
    let mut cursor = 0;
    loop {
        let polled = processes
            .poll(&started.process_id, Some(cursor), EXIT_TRIPWIRE)
            .await
            .unwrap();
        cursor = polled.next_cursor;
        if !matches!(polled.state, State::Starting | State::Running) {
            break;
        }
    }
    let history = BackgroundHistory::open(home.path());

    background.follow_in(history.load(&session));
    background.record();

    let ended: Vec<_> = history
        .ended(&session)
        .work
        .into_iter()
        .map(|ended| (ended.work.item, ended.work.status, ended.work.exit_code))
        .collect();
    assert_eq!(
        (background.pending(), ended),
        (
            Vec::new(),
            vec![(
                BackgroundItem::Process {
                    id: started.process_id
                },
                BackgroundStatus::Completed,
                Some(0)
            )]
        )
    );
}

// Covers: a subagent somebody stopped is recorded cancelled, and one that its
// session's shutdown ended lost, which its parent is told of as the daemon's
// doing. Both runs end the same way; only who asked differs.
// Owner: daemon background watcher.
#[tokio::test]
async fn a_subagent_nobody_stopped_is_recorded_lost() {
    let home = TempDir::new().unwrap();
    let session = SessionId::new();
    let subagents = SubagentManager::new(
        crate::tools::sessions::host(crate::usage::ledger(cfg!(test))),
        rho_sessions::config::Config::default(),
        home.path().join("config.toml"),
        home.path().to_path_buf(),
        SubagentPool::Own,
    );
    let status = |state| RunStatus {
        state,
        ..RunStatus::default()
    };
    let runs = ["aaaaaa", "bbbbbb"].map(|run| {
        let (state, states) = watch::channel(status(RunState::Running));
        let (complete, completion) = watch::channel(false);
        let handle =
            AgentRunHandle::controlled_for_test(states, completion, RunCancellation::new());
        subagents.insert_handle_for_test(run, session.as_str(), handle);
        (state, complete)
    });
    // As a client's stop does.
    subagents.cancel(session.as_str(), "aaaaaa").unwrap();
    for (state, complete) in &runs {
        state.send_replace(status(RunState::Stopped));
        complete.send_replace(true);
    }
    let background = SessionBackground::for_tests(
        session.as_str(),
        BackgroundWait::HostTurns,
        /*processes*/ None,
        Some(subagents),
    );
    let history = BackgroundHistory::open(home.path());

    background.follow_in(history.load(&session));
    background.record();

    let ended = history.ended(&session).work.into_iter();
    let ended: Vec<_> = ended
        .map(|ended| (ended.work.item, ended.work.status))
        .collect();
    let item = |run: &str| BackgroundItem::Subagent {
        run: run.to_owned(),
        session: None,
    };
    assert_eq!(
        ended,
        [
            (item("aaaaaa"), BackgroundStatus::Cancelled),
            (item("bbbbbb"), BackgroundStatus::Lost),
        ]
    );
}

#[cfg(unix)]
mod slow_disk {
    use std::{ffi::CString, os::unix::ffi::OsStrExt as _, sync::Arc};

    use tempfile::TempDir;
    use tokio::{task::spawn_blocking, time::timeout};

    use crate::app::daemon_host::{
        jobs::{JobRegistry, JobStore},
        sessions::{
            job_record::SessionJobRecord,
            reopen::FirstTurn,
            test_sessions::{opened_unadded, Load, TEST_BUDGET},
            Sessions,
        },
    };
    use rho_pull_requests::ScriptedForge;
    use rho_sessions::app::session_runtime::HangUntilCancel;

    // Covers: a session opening while the disk does not give its record of
    // background work, which holds up every request
    // Owner: daemon background watcher.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_record_the_disk_keeps_back_holds_up_no_other_session() {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let jobs = JobRegistry::open(JobStore::open(home.path()).unwrap());
        let sessions = Sessions::new(Arc::new(jobs), home.path(), ScriptedForge::new());
        let (job, opened) = opened_unadded(
            &sessions,
            &root,
            Load::Saved,
            Arc::new(HangUntilCancel),
            /*parent*/ None,
        )
        .await;
        let id = opened.engine.session_id().clone();
        // Read once, before the record is one that waits.
        sessions.background_history.lost(&id);
        let record = home.path().join("daemon/background");
        let record = record.join(rho_daemon_records::name_of(&id).unwrap());
        let path = CString::new(record.as_os_str().as_bytes()).unwrap();
        // SAFETY: `path` is a live, NUL-terminated C string.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);

        let adding = tokio::spawn({
            let sessions = Arc::clone(&sessions);
            async move {
                let job = SessionJobRecord::Register(job);
                sessions.add(job, opened, FirstTurn::Prompt).await
            }
        });
        // Opens once the daemon reads the record, which then waits for its end.
        let open = move || std::fs::OpenOptions::new().write(true).open(record);
        let disk = timeout(TEST_BUDGET, spawn_blocking(open))
            .await
            .expect("nothing read the record")
            .unwrap()
            .unwrap();
        let others = spawn_blocking({
            let sessions = Arc::clone(&sessions);
            move || sessions.loaded().len()
        });
        let others = timeout(TEST_BUDGET, others).await;
        drop(disk);
        others
            .expect("the read of one session's record held up the others")
            .unwrap();
        adding.await.unwrap().unwrap();
    }
}

// Covers: a session's background record that waits for a disk that hangs
// holds the worker that every other session's turns run on.
// Owner: daemon background watcher.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_record_that_hangs_holds_up_no_other_session() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let session = load(&sessions, &root, Load::Saved).await;
    let history = sessions.background_history.load(&session.id);
    let (release, save) = hang_save(&sessions.background_history, &session.id);

    // The one worker takes them in this order.
    sessions.watch_background(&session, history);
    let (went_on, other) = std::sync::mpsc::channel();
    tokio::spawn(async move { went_on.send(()) });
    // Not a wait of the runtime: its timers stop with its worker.
    let other = other.recv_timeout(TEST_BUDGET);
    drop(release);
    save.join().unwrap();

    other.expect("another session goes on");
}
