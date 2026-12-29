use super::*;
use pretty_assertions::assert_eq;
use std::{
    cell::RefCell,
    sync::{mpsc, TryLockError},
};

type StatusReadHook = Box<dyn FnOnce()>;

thread_local! {
    /// Runs once, in this thread's next status write, between its read and
    /// its replace.
    static AFTER_STATUS_READ: RefCell<Option<StatusReadHook>> = const { RefCell::new(None) };
}

pub(super) fn after_status_read() {
    if let Some(hook) = AFTER_STATUS_READ.take() {
        hook();
    }
}

#[test]
fn converts_usd_amounts_to_micros() {
    assert_eq!(usd_to_micros(0.0388), 38_800);
    assert_eq!(usd_to_micros(1.5), 1_500_000);
    assert_eq!(usd_to_micros(0.0), 0);
    assert_eq!(usd_to_micros(-1.0), 0);
    assert_eq!(usd_to_micros(f64::NAN), 0);
}

#[test]
fn write_status_repeatedly_replaces_existing_result_json() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(RESULT_FILE_NAME);
    let mut status = RunStatus {
        state: RunState::Starting,
        agent_id: Some("alpha".into()),
        last_activity: Some("starting".into()),
        ..RunStatus::default()
    };
    write_status(&path, &status).unwrap();
    assert_eq!(read_status(&path).unwrap().state, RunState::Starting);

    status.state = RunState::Running;
    status.last_activity = Some("running".into());
    write_status(&path, &status).unwrap();
    assert_eq!(read_status(&path).unwrap().state, RunState::Running);

    status.state = RunState::Ok;
    status.result = Some("done".into());
    write_status(&path, &status).unwrap();
    let loaded = read_status(&path).unwrap();
    assert_eq!(loaded.state, RunState::Ok);
    assert_eq!(loaded.result.as_deref(), Some("done"));
}

// Covers: a later status write without a title must keep the generated title.
// Owner: run status persistence
#[test]
fn write_status_preserves_an_existing_title() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(RESULT_FILE_NAME);
    let titled = RunStatus {
        state: RunState::Running,
        agent_id: Some("worker".into()),
        title: Some("Review the auth path".into()),
        last_activity: Some("tool: read".into()),
        ..RunStatus::default()
    };
    write_status(&path, &titled).unwrap();

    let update = RunStatus {
        state: RunState::Running,
        agent_id: Some("worker".into()),
        last_activity: Some("responding".into()),
        ..RunStatus::default()
    };
    write_status(&path, &update).unwrap();
    let loaded = read_status(&path).unwrap();
    assert_eq!(loaded.title.as_deref(), Some("Review the auth path"));
    assert_eq!(loaded.last_activity.as_deref(), Some("responding"));
}

// Covers: a stale `Running` write that has read the file must not land after
// a concurrent terminal write, which would leave a failed run running forever.
// Owner: run status persistence
#[test]
fn stale_running_write_does_not_land_after_a_racing_terminal_write() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(RESULT_FILE_NAME);
    let status = |state| RunStatus {
        state,
        ..RunStatus::default()
    };
    write_status(&path, &status(RunState::Running)).unwrap();

    std::thread::scope(|scope| {
        let (read, stale_read) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let (stale_path, stale) = (&path, status(RunState::Running));
        scope.spawn(move || {
            // Parks the stale write until the test releases it.
            AFTER_STATUS_READ.set(Some(Box::new(move || {
                read.send(()).unwrap();
                released.recv().unwrap();
            })));
            write_status(stale_path, &stale).unwrap();
        });
        stale_read.recv().unwrap();
        // Lock held: release the stale write first, or the terminal one would
        // wait on it forever. Lock not held: the terminal write lands first,
        // and the stale one would overwrite it.
        if matches!(
            status_write_lock(&path).try_lock(),
            Err(TryLockError::WouldBlock)
        ) {
            release.send(()).unwrap();
        }
        write_status(&path, &status(RunState::Error)).unwrap();
        // Nobody listens when the stale write was released above.
        let _ = release.send(());
    });

    assert_eq!(read_status(&path).unwrap().state, RunState::Error);
}

// Covers: one run's status write, waiting for the disk, must not hold up
// another run's.
// Owner: run status persistence
#[test]
fn a_status_write_does_not_wait_for_another_runs() {
    let directory = tempfile::tempdir().unwrap();
    let held = status_write_lock(&directory.path().join(RESULT_FILE_NAME));
    // Two files may share a lock; nearly all don't.
    let other = (0..100)
        .map(|run| directory.path().join(format!("{run}.json")))
        .find(|path| !std::ptr::eq(status_write_lock(path), held))
        .expect("runs have locks of their own");

    let _writing = held.lock().unwrap();
    write_status(&other, &RunStatus::default()).unwrap();
    assert_eq!(read_status(&other), Some(RunStatus::default()));
}

#[test]
fn terminal_status_is_not_overwritten_by_nonterminal() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(RESULT_FILE_NAME);
    let terminal = RunStatus {
        state: RunState::Error,
        agent_id: Some("alpha".into()),
        error: Some("fallback error".into()),
        ..RunStatus::default()
    };
    write_status(&path, &terminal).unwrap();

    let running = RunStatus {
        state: RunState::Running,
        agent_id: Some("alpha".into()),
        last_activity: Some("stale running".into()),
        ..RunStatus::default()
    };
    write_status(&path, &running).unwrap();
    let loaded = read_status(&path).unwrap();
    assert_eq!(loaded.state, RunState::Error);
    assert_eq!(loaded.agent_id.as_deref(), Some("alpha"));
    assert_eq!(loaded.error.as_deref(), Some("fallback error"));
    assert!(loaded.finished_at.is_some());

    // Terminal-to-terminal remains allowed (for example Stopped after cancel).
    let stopped = RunStatus {
        state: RunState::Stopped,
        agent_id: Some("alpha".into()),
        last_activity: Some("cancelled".into()),
        ..RunStatus::default()
    };
    write_status(&path, &stopped).unwrap();
    assert_eq!(read_status(&path).unwrap().state, RunState::Stopped);

    // Normal starting -> running -> terminal still works on a fresh file.
    let path2 = directory.path().join("fresh.json");
    write_status(
        &path2,
        &RunStatus {
            state: RunState::Starting,
            ..RunStatus::default()
        },
    )
    .unwrap();
    write_status(
        &path2,
        &RunStatus {
            state: RunState::Running,
            ..RunStatus::default()
        },
    )
    .unwrap();
    write_status(
        &path2,
        &RunStatus {
            state: RunState::Ok,
            result: Some("done".into()),
            ..RunStatus::default()
        },
    )
    .unwrap();
    let loaded = read_status(&path2).unwrap();
    assert_eq!(loaded.state, RunState::Ok);
    assert_eq!(loaded.result.as_deref(), Some("done"));
}

#[test]
fn initialize_status_replaces_prior_terminal_for_new_run() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(RESULT_FILE_NAME);

    write_status(
        &path,
        &RunStatus {
            state: RunState::Ok,
            agent_id: Some("old".into()),
            result: Some("previous run".into()),
            ..RunStatus::default()
        },
    )
    .unwrap();
    assert_eq!(read_status(&path).unwrap().state, RunState::Ok);

    // Same-run monotonic write must not demote the prior terminal file.
    write_status(
        &path,
        &RunStatus {
            state: RunState::Starting,
            agent_id: Some("new".into()),
            ..RunStatus::default()
        },
    )
    .unwrap();
    assert_eq!(read_status(&path).unwrap().state, RunState::Ok);

    // New-run initialization deliberately replaces the prior terminal snapshot.
    initialize_status(
        &path,
        &RunStatus {
            state: RunState::Starting,
            agent_id: Some("new".into()),
            last_activity: Some("starting".into()),
            ..RunStatus::default()
        },
    )
    .unwrap();
    assert_eq!(read_status(&path).unwrap().state, RunState::Starting);
    assert_eq!(read_status(&path).unwrap().agent_id.as_deref(), Some("new"));

    write_status(
        &path,
        &RunStatus {
            state: RunState::Running,
            agent_id: Some("new".into()),
            last_activity: Some("running".into()),
            ..RunStatus::default()
        },
    )
    .unwrap();
    assert_eq!(read_status(&path).unwrap().state, RunState::Running);

    write_status(
        &path,
        &RunStatus {
            state: RunState::Error,
            agent_id: Some("new".into()),
            error: Some("new run failed".into()),
            ..RunStatus::default()
        },
    )
    .unwrap();
    let loaded = read_status(&path).unwrap();
    assert_eq!(loaded.state, RunState::Error);
    assert_eq!(loaded.error.as_deref(), Some("new run failed"));
    assert_eq!(loaded.agent_id.as_deref(), Some("new"));
}

#[test]
fn normalize_id_lowercases_hex_and_rejects_invalid() {
    assert_eq!(normalize_id("26BC7E").unwrap(), "26bc7e");
    assert_eq!(normalize_id("abcdef").unwrap(), "abcdef");
    assert!(normalize_id("26bc7").is_err());
    assert!(normalize_id("26bc7g").is_err());
    assert!(normalize_id("zzzzzz").is_err());
}

#[test]
fn old_status_files_without_parent_session_id_still_parse() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(RESULT_FILE_NAME);
    std::fs::write(
        &path,
        r#"{
  "state": "ok",
  "agent_id": "worker",
  "turns": 1
}"#,
    )
    .unwrap();

    let status = read_status(&path).unwrap();
    assert_eq!(status.state, RunState::Ok);
    assert_eq!(status.parent_session_id, None);
    assert_eq!(status.runtime, None);
    assert_eq!(status.started_at, None);
    assert_eq!(status.finished_at, None);
}

// Covers: a run recorded by the removed cursor runtime still reads, so it
// stays listed, and keeps its runtime name instead of passing for another.
// Owner: subagent status storage
#[test]
fn a_run_recorded_by_a_retired_runtime_still_reads() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(RESULT_FILE_NAME);
    std::fs::write(
        &path,
        r#"{"state": "ok", "agent_id": "worker", "runtime": "cursor", "turns": 1}"#,
    )
    .unwrap();

    let status = read_status(&path).unwrap();
    assert_eq!(
        status.runtime,
        Some(RecordedRuntime::Retired(RetiredRuntime::Cursor))
    );
}

#[test]
fn runtime_and_timing_fields_round_trip_in_status_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(RESULT_FILE_NAME);
    let status = RunStatus {
        state: RunState::Ok,
        agent_id: Some("worker".into()),
        runtime: Some(crate::agent_runtime::AgentRuntime::ClaudeCli.into()),
        started_at: Some(1_700_000_000),
        finished_at: Some(1_700_000_042),
        ..RunStatus::default()
    };
    initialize_status(&path, &status).unwrap();
    let loaded = read_status(&path).unwrap();
    assert_eq!(
        loaded.runtime,
        Some(crate::agent_runtime::AgentRuntime::ClaudeCli.into())
    );
    assert_eq!(loaded.started_at, Some(1_700_000_000));
    assert_eq!(loaded.finished_at, Some(1_700_000_042));
    assert_eq!(
        loaded
            .elapsed_duration(9_999)
            .map(|elapsed| elapsed.as_secs()),
        Some(42)
    );
}

#[test]
fn write_status_stamps_finished_at_for_terminal_snapshots() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(RESULT_FILE_NAME);
    let status = RunStatus {
        state: RunState::Ok,
        agent_id: Some("worker".into()),
        started_at: Some(1_700_000_000),
        ..RunStatus::default()
    };
    write_status(&path, &status).unwrap();
    let loaded = read_status(&path).unwrap();
    assert!(loaded.finished_at.is_some());
    assert!(loaded.finished_at.unwrap() >= loaded.started_at.unwrap());
}

// Covers: a late title stamp must not rewrite result, activity, or finish time.
// Owner: subagent status persistence
#[test]
fn apply_generated_title_preserves_other_fields() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(RESULT_FILE_NAME);
    write_status(
        &path,
        &RunStatus {
            state: RunState::Ok,
            agent_id: Some("worker".into()),
            result: Some("done".into()),
            last_activity: Some("finished".into()),
            finished_at: Some(1_700_000_042),
            ..RunStatus::default()
        },
    )
    .unwrap();

    apply_generated_title(&path, "Review the auth path").unwrap();

    let loaded = read_status(&path).unwrap();
    assert_eq!(loaded.title.as_deref(), Some("Review the auth path"));
    assert_eq!(loaded.state, RunState::Ok);
    assert_eq!(loaded.result.as_deref(), Some("done"));
    assert_eq!(loaded.last_activity.as_deref(), Some("finished"));
    assert_eq!(loaded.finished_at, Some(1_700_000_042));
}

#[test]
fn write_status_preserves_existing_terminal_finished_at() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(RESULT_FILE_NAME);
    let original = RunStatus {
        state: RunState::Error,
        agent_id: Some("worker".into()),
        started_at: Some(1_700_000_000),
        finished_at: Some(1_700_000_042),
        error: Some("first failure".into()),
        ..RunStatus::default()
    };
    write_status(&path, &original).unwrap();
    assert_eq!(read_status(&path).unwrap().finished_at, Some(1_700_000_042));

    // Later terminal snapshot omits finished_at; keep the first durable finish.
    let upgraded = RunStatus {
        state: RunState::Stopped,
        agent_id: Some("worker".into()),
        started_at: Some(1_700_000_000),
        last_activity: Some("cancelled after error".into()),
        error: Some("first failure".into()),
        ..RunStatus::default()
    };
    write_status(&path, &upgraded).unwrap();
    let loaded = read_status(&path).unwrap();
    assert_eq!(loaded.state, RunState::Stopped);
    assert_eq!(loaded.finished_at, Some(1_700_000_042));
}

#[test]
fn format_elapsed_secs_covers_second_minute_and_hour_buckets() {
    assert_eq!(format_elapsed_secs(12), "12s");
    assert_eq!(format_elapsed_secs(65), "1m 05s");
    assert_eq!(format_elapsed_secs(3_725), "1h 02m");
}
