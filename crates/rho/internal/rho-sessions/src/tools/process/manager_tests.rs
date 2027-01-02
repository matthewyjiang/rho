use super::*;
use crate::tools::process::{record::RetainedChunk, Chunk};
use pretty_assertions::assert_eq;

// Covers: a partial line split across reads, terminal progress updates and
// trailing blank lines must not hide the last output or split a UTF-8 character.
// Owner: process manager's host preview.
#[test]
fn preview_follows_the_last_nonblank_line_across_chunks() {
    let (manager, record) = manager_with_record(State::Running);
    let push = |text: &str| {
        super::super::supervisor::push(
            &record,
            Stream::Stdout,
            text.as_bytes().to_vec(),
            &manager.limits(),
        )
    };
    push("  \r\n");
    assert_eq!(manager.preview("fixture"), None);
    push("old\n10%\r20");
    push("%\r\n\n");
    assert_eq!(manager.preview("fixture").as_deref(), Some("20%"));
    push(&"🦀".repeat(81));
    assert_eq!(manager.preview("fixture"), Some("🦀".repeat(80)));
}

// Covers: exact page boundaries across empty/mixed streams and cursor digit widths.
// Owner: process snapshot paging; OS tests do not exercise exact byte boundaries.
#[test]
fn bounded_snapshot_matches_formatted_prefix_budgets() {
    let (_manager, record) = manager_with_record(State::Exited);
    {
        let mut r = record.lock().unwrap();
        r.command = "echo \\\nUnicode: 🦀".into();
        r.exit_code = Some(7);
        r.detail = Some("terminal detail".into());
        for (index, text) in ["", "out\n", "", "err🦀", "more", "tail"]
            .into_iter()
            .enumerate()
        {
            r.chunks.push_back(RetainedChunk {
                chunk: Chunk {
                    cursor: 8 + index as u64,
                    stream: if index % 2 == 0 {
                        super::super::Stream::Stderr
                    } else {
                        super::super::Stream::Stdout
                    },
                    text: text.into(),
                },
                byte_cost: text.len(),
            });
        }
        r.next = 14;
    }
    let full = snapshot(&record, 0);
    for budget in 0..=super::super::output::format_snapshot(&full).len() + 16 {
        let mut expected = full.clone();
        expected.chunks.clear();
        expected.next_cursor = full.first_cursor;
        for chunk in &full.chunks {
            let mut candidate = expected.clone();
            candidate.chunks.push(chunk.clone());
            candidate.next_cursor = chunk.cursor + 1;
            candidate.output_pending = true;
            if super::super::output::format_snapshot(&candidate).len() > budget {
                if expected.chunks.is_empty() {
                    expected.next_cursor = chunk.cursor + 1;
                }
                break;
            }
            expected = candidate;
        }
        expected.output_pending = expected.next_cursor < expected.available_cursor;
        let actual = snapshot_bounded(&record, 0, budget);
        assert_eq!(actual.chunks, expected.chunks, "budget={budget}");
        assert_eq!(
            super::super::output::format_snapshot(&actual),
            super::super::output::format_snapshot(&expected),
            "budget={budget}"
        );
    }
}

// Covers: a terminal snapshot returned at poll timeout acknowledges the exit,
// including when restoring an earlier automatic-delivery reservation afterward.
// Owner: process manager. A manual clock forces the otherwise narrow timeout race.
#[tokio::test(start_paused = true)]
async fn terminal_poll_timeout_acknowledgement_survives_reservation_restore() {
    let (manager, record) = manager_with_record(State::Running);
    let wait = Duration::from_secs(1); // Manual-clock interval, not a wall-clock synchronization delay.
    let poll = manager.poll_bounded("fixture", None, wait, usize::MAX);
    tokio::pin!(poll);
    assert!(futures_util::poll!(&mut poll).is_pending());
    {
        let mut record = record.lock().unwrap();
        record.state = State::Exited;
        record.exit_code = Some(7);
    }
    let reserved = manager.take_notifications();
    assert_eq!(reserved.len(), 1);
    tokio::time::advance(wait).await;
    let snapshot = poll.await.unwrap();
    assert_eq!(
        (snapshot.state, snapshot.exit_code),
        (State::Exited, Some(7))
    );
    manager.restore_notifications(&reserved);
    assert!(manager.take_notifications().is_empty());
}

// Covers: a poll counts output as read only from where polls left off, so what
// a poll skipped is still unread for the stop that answers with it.
// Owner: process manager poll bookkeeping.
#[tokio::test]
async fn a_poll_that_skips_output_leaves_it_unread() {
    let (manager, record) = manager_with_record(State::Running);
    {
        let mut record = record.lock().unwrap();
        for cursor in 0..3 {
            record.chunks.push_back(RetainedChunk {
                chunk: Chunk {
                    cursor,
                    stream: super::super::Stream::Stdout,
                    text: "text".into(),
                },
                byte_cost: 4,
            });
        }
        record.next = 3;
    }
    for (cursor, read_to) in [(1, 0), (50, 0), (0, 3), (3, 3)] {
        let poll = manager.poll("fixture", Some(cursor), Duration::ZERO).await;
        poll.unwrap();
        assert_eq!(record.lock().unwrap().read_to, read_to, "{cursor}");
    }
}

// Covers: failed spawn/ProcessTree attachment uses the same handoff gate as
// supervisor exits, so an unseen startup failure remains queued after closing.
// Owner: process terminal publication, independent of process exit polling.
#[test]
fn failed_start_publication_waits_for_snapshot_handoff() {
    let (manager, record) = manager_with_record(State::Starting);
    let publication = Arc::new(std::sync::Barrier::new(2));
    let worker = {
        let _snapshot = crate::app::notification_delivery::lock();
        let worker = {
            let publication = Arc::clone(&publication);
            let record = Arc::clone(&record);
            let exited = Arc::clone(&manager.exited);
            std::thread::spawn(move || {
                publication.wait();
                mark_terminal(
                    &record,
                    State::FailedToStart,
                    Some("fixture spawn failure".into()),
                    &exited,
                );
            })
        };
        publication.wait();
        assert!(manager.take_notifications().is_empty());
        assert_eq!(record.lock().unwrap().state, State::Starting);
        worker
    };
    worker.join().unwrap();
    let notifications = manager.take_notifications();
    assert_eq!(
        notifications
            .iter()
            .map(|notice| (notice.process_id.as_str(), notice.state))
            .collect::<Vec<_>>(),
        vec![("fixture", State::FailedToStart)]
    );
}

// Covers: a finished, undelivered process stays on the rail with its exit code
// and an elapsed time frozen at its exit, not ticking or showing quiet time.
// Owner: process manager. Fixture instants keep a real process's run time out.
#[test]
fn live_summaries_freeze_terminal_rows_at_completion() {
    let (manager, record) = manager_with_record(State::Exited);
    let started = Instant::now()
        .checked_sub(Duration::from_secs(5))
        .expect("monotonic clock is past 5s");
    {
        let mut record = record.lock().unwrap();
        record.started = started;
        record.last_output_at = Some(started + Duration::from_secs(1));
        record.exited_at = Some(started + Duration::from_secs(2));
        // Something held its output open for longer.
        record.completed = Some(started + Duration::from_secs(4));
        record.exit_code = Some(0);
    }
    assert_eq!(
        manager.live_summaries(),
        vec![super::super::LiveProcessSummary {
            process_id: "fixture".into(),
            command: "fixture".into(),
            state: State::Exited,
            elapsed_seconds: 2,
            quiet_seconds: None,
            exit_code: Some(0),
        }]
    );
}

// Covers: a terminal poll can be the only copy of a helper claim when
// another start needs its slot. Owner: manager retention and settlement.
#[cfg(unix)]
#[tokio::test]
async fn terminal_helper_claim_holds_its_slot_until_saved() {
    use crate::app::lost_work::ReadEnds;
    use crate::session::settled_turn::TurnSave;

    let (manager, record) = manager_with_record(State::Exited);
    let home = tempfile::tempdir().unwrap();
    let session = rho_sdk::SessionId::from_string("fixture").unwrap();
    {
        let mut inner = manager.inner.lock().unwrap();
        inner.helpers = Some(super::super::helper::Binding::new(home.path(), &session));
        inner.limits.max_records = 1;
        let mut record = record.lock().unwrap();
        record.bind_helper();
        record.completed = Some(Instant::now());
        record.chunks.push_back(RetainedChunk {
            chunk: Chunk {
                cursor: 0,
                stream: super::super::Stream::Stdout,
                text: "text".into(),
            },
            byte_cost: 4,
        });
        record.next = 1;
    }
    manager.poll("fixture", None, Duration::ZERO).await.unwrap();
    let error = manager.inner.lock().unwrap().prune_for_start().unwrap_err();
    assert!(error.contains("process record limit"));
    assert!(
        manager
            .poll("fixture", None, Duration::ZERO)
            .await
            .unwrap()
            .truncated
    );

    let ends = ReadEnds {
        processes: Some(manager.clone()),
        subagents: None,
        workflows: None,
        lost: None,
        triggers: None,
    };
    let failed = ends.save_with_processes(TurnSave::Step.into(), |_| anyhow::bail!("disk full"));
    assert!(failed.is_err());
    manager.conversation_saved(SavedResults::All);
    ends.save_with_processes(TurnSave::Step.into(), |turn| {
        assert_eq!(turn.consumed_processes, vec!["fixture".to_owned()]);
        Ok(())
    })
    .unwrap();
    manager.inner.lock().unwrap().prune_for_start().unwrap();
    assert!(manager.get("fixture").is_err());
}

fn manager_with_record(state: State) -> (ProcessManager, SharedRecord) {
    let manager = ProcessManager::new(ProcessLimits::default());
    let role = ProcessRole::Task {
        keep_warm: KeepWarm::Off,
    };
    let mut record = Record::new("fixture".into(), "fixture".into(), role);
    record.state = state;
    let record = Arc::new(Mutex::new(record));
    manager
        .inner
        .lock()
        .unwrap()
        .records
        .insert("fixture".into(), record.clone());
    (manager, record)
}
