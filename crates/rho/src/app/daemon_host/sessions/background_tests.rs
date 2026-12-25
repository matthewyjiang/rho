use std::time::Duration;

use pretty_assertions::assert_eq;
use rho_protocol::{BackgroundItem, BackgroundStatus};
use rho_sdk::SessionId;
use tempfile::TempDir;

use super::SessionBackground;
use crate::{
    app::{
        daemon_host::sessions::background_history::BackgroundHistory,
        session_runtime::BackgroundWait,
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
