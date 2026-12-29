use std::time::Duration;

use pretty_assertions::assert_eq;
use rho_protocol::{BackgroundItem, BackgroundStatus};
use rho_sdk::SessionId;
use rho_tools::cancellation::RunCancellation;
use tempfile::TempDir;
use tokio::sync::watch;

use super::SessionBackground;
use crate::{
    app::{
        agent_executor::AgentRunHandle,
        daemon_host::sessions::background_history::BackgroundHistory,
        session_runtime::BackgroundWait, subagent_manager::SubagentManager,
        subagent_pool::SubagentPool,
    },
    tools::process::{ProcessLimits, ProcessManager, State},
};
use rho_other_agents::subagent::{RunState, RunStatus};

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
        crate::config::Config::default(),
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
