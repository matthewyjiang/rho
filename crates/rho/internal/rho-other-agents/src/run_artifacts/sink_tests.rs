use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use tempfile::TempDir;
use tokio::sync::watch;

use super::test_support::{queue_pause, test_identity, GATE_BUDGET};
use super::*;
use crate::run_artifacts::AttachmentReader;

/// Journal shape a replaying reader observes, with adjacent text deltas merged.
///
/// Coalescing may reduce how many delta events reach disk, so the number of
/// events is not part of the contract. The concatenated text and its position
/// relative to every other event are.
#[derive(Debug, PartialEq)]
enum Replayed {
    Prompt(String),
    Text(String),
    Notice(String),
    Completed,
    Other(String),
}

fn replay(path: &Path) -> Vec<Replayed> {
    let mut reader = AttachmentReader::new(path.to_path_buf());
    let mut replayed: Vec<Replayed> = Vec::new();
    for event in reader.read_new().unwrap() {
        let next = match event {
            AttachmentEvent::Prompt(text) => Replayed::Prompt(text),
            AttachmentEvent::AssistantTextDelta(text) => {
                if let Some(Replayed::Text(previous)) = replayed.last_mut() {
                    previous.push_str(&text);
                    continue;
                }
                Replayed::Text(text)
            }
            AttachmentEvent::Notice(text) => Replayed::Notice(text),
            AttachmentEvent::Completed => Replayed::Completed,
            other => Replayed::Other(format!("{other:?}")),
        };
        replayed.push(next);
    }
    replayed
}

// Covers: a stream far larger than the writer queue must keep attach journal
// recording alive and replay the exact ordered text, even when the sink
// coalesces bursts. Windows journal flush is slower; the sink budget must
// still accept the burst instead of disabling recording.
// Owner: run-artifact sink (writer queue backpressure and journal replay)
#[test]
fn burst_of_deltas_keeps_recording_and_replays_losslessly() {
    const DELTAS: usize = 5_000;
    const NOTICE_AFTER: usize = DELTAS / 2;

    let directory = TempDir::new().unwrap();
    let path = directory.path().join(subagent::RESULT_FILE_NAME);
    let mut sink = RunArtifactSink::open(path.clone(), &test_identity(), "prompt", None).unwrap();

    let mut before_notice = String::new();
    let mut after_notice = String::new();
    for index in 0..DELTAS {
        let text = format!("chunk-{index} ");
        if index <= NOTICE_AFTER {
            before_notice.push_str(&text);
        } else {
            after_notice.push_str(&text);
        }
        sink.write_attachment(AttachmentEvent::AssistantTextDelta(text));
        if index == NOTICE_AFTER {
            sink.write_attachment(AttachmentEvent::Notice("halfway".into()));
        }
    }
    sink.finish_ok(Some("done".into()));

    assert_eq!(sink.status.attachment_error, None);
    assert_eq!(sink.status.state, RunState::Ok);
    assert_eq!(
        replay(&path.with_file_name(subagent::ATTACHMENT_FILE_NAME)),
        vec![
            Replayed::Prompt("prompt".into()),
            Replayed::Text(before_notice),
            Replayed::Notice("halfway".into()),
            Replayed::Text(after_notice),
            Replayed::Completed,
        ]
    );
}

// Covers: a detached writer must eventually close its journal even after queue
// overflow, retaining the truncation diagnostic. Terminal status alone is not
// a writer-completion signal.
// Owner: run-artifact sink (finish ordering and queue backpressure)
#[tokio::test]
async fn detached_finish_keeps_terminal_attachment_after_queue_overflow() {
    use crate::run_artifacts::test_support::wait_for_writer;

    for overflow in [false, true] {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join(subagent::RESULT_FILE_NAME);
        let (status_tx, status_rx) = watch::channel(RunStatus::default());
        let mut sink =
            RunArtifactSink::open(path.clone(), &test_identity(), "prompt", Some(status_tx))
                .unwrap();
        let (entered, mut resume) = queue_pause(&sink);
        entered.recv_timeout(GATE_BUDGET).unwrap();

        if overflow {
            // Fill every slot while the writer is held, then force a real
            // enqueue-budget failure. A second gate lets the queue drain before
            // Finish without letting its terminal event reach disk yet.
            for _ in 0..QUEUE_CAPACITY - 1 {
                assert!(sink.enqueue(WriterCommand::Status(sink.status.clone())));
            }
            let (entered, next_resume) = queue_pause(&sink);
            sink.write_attachment(AttachmentEvent::Notice("overflow".into()));
            assert!(sink.status.attachment_error.is_some());
            assert!(!sink.attachment_enabled);
            resume.send(()).unwrap();
            resume = next_resume;
            entered.recv_timeout(GATE_BUDGET).unwrap();
        }

        // The gate, not elapsed time, holds the writer beyond this budget.
        sink.finish_with_join_budget(RunEnd::Completed(None), Duration::ZERO);
        let early_status = subagent::read_status(&path).unwrap();
        assert_eq!(early_status.state, RunState::Ok);
        assert_eq!(early_status.attachment_error.is_some(), overflow);
        let journal = path.with_file_name(subagent::ATTACHMENT_FILE_NAME);
        assert_eq!(replay(&journal), vec![Replayed::Prompt("prompt".into())]);
        drop(sink);
        assert!(
            status_rx.has_changed().is_ok(),
            "detached writer owns sender"
        );

        resume.send(()).unwrap();
        let final_status = wait_for_writer(status_rx).await;
        assert_eq!(
            final_status.finished_at,
            Some(early_status.finished_at.unwrap())
        );
        assert_eq!(final_status.attachment_error, early_status.attachment_error);
        assert_eq!(subagent::read_status(&path).unwrap(), final_status);
        assert_eq!(
            replay(&journal),
            vec![Replayed::Prompt("prompt".into()), Replayed::Completed],
            "overflow: {overflow}; attachment_error: {:?}",
            final_status.attachment_error
        );
    }
}

// Covers: reasoning and assistant text are separate streams, so coalescing must
// never fold one into the other or reorder them.
// Owner: run-artifact sink (journal replay)
#[test]
fn coalescing_keeps_reasoning_and_text_streams_separate() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join(subagent::RESULT_FILE_NAME);
    let mut sink = RunArtifactSink::open(path.clone(), &test_identity(), "prompt", None).unwrap();

    for _ in 0..512 {
        sink.write_attachment(AttachmentEvent::ReasoningDelta("think ".into()));
        sink.write_attachment(AttachmentEvent::AssistantTextDelta("say ".into()));
    }
    sink.finish_ok(None);

    assert_eq!(sink.status.attachment_error, None);
    let events = {
        let mut reader = AttachmentReader::new(path.with_file_name(subagent::ATTACHMENT_FILE_NAME));
        reader.read_new().unwrap()
    };
    let mut reasoning = String::new();
    let mut text = String::new();
    let mut interleavings = 0_usize;
    let mut last_was_reasoning = false;
    for event in &events {
        match event {
            AttachmentEvent::ReasoningDelta(chunk) => {
                reasoning.push_str(chunk);
                if !last_was_reasoning {
                    interleavings += 1;
                }
                last_was_reasoning = true;
            }
            AttachmentEvent::AssistantTextDelta(chunk) => {
                text.push_str(chunk);
                last_was_reasoning = false;
            }
            _ => {}
        }
    }
    assert_eq!(reasoning, "think ".repeat(512));
    assert_eq!(text, "say ".repeat(512));
    // Every reasoning run is followed by text, so the streams stay ordered pairs
    // no matter how many deltas merged inside each run.
    assert_eq!(interleavings, 512);
}

// Covers: a title that arrives while the sink is constructed must survive the
// first watch publish, not only the on-disk result file.
// Owner: run-artifact sink
#[test]
fn continue_from_keeps_a_title_written_during_construction() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join(subagent::RESULT_FILE_NAME);
    let started = RunStatus {
        state: RunState::Starting,
        agent_id: Some("worker".into()),
        last_activity: Some("starting".into()),
        ..RunStatus::default()
    };
    subagent::initialize_status(&path, &started).unwrap();
    let (tx, rx) = watch::channel(started.clone());
    let live_title = Arc::new(Mutex::new(Some("Review the auth path".into())));

    let mut sink = RunArtifactSink::continue_from(
        path,
        started,
        Some(super::AttachmentEvent::Prompt("prompt".into())),
        Some(tx),
        Some(Arc::clone(&live_title)),
        super::JournalStart::New,
    )
    .unwrap();
    assert_eq!(rx.borrow().title.as_deref(), Some("Review the auth path"));
    assert_eq!(rx.borrow().last_activity.as_deref(), Some("starting"));

    sink.mark_running("tool: read");

    assert_eq!(sink.status.title.as_deref(), Some("Review the auth path"));
    assert_eq!(rx.borrow().title.as_deref(), Some("Review the auth path"));
    assert_eq!(rx.borrow().last_activity.as_deref(), Some("tool: read"));
}

// Covers: the title task writes a run's title into the live slot and then the
// watch channel, beside the sink, so the title can reach the channel after
// the sink last read the slot. The sink's later publishes, here a progress
// update and its finish, must not erase it, and the sink takes it as its own:
// the daemon's job takes the title from the channel, and a run whose title
// was erased lists its task forever. The slot stays empty here, as it looks
// to a sink that read it just before the title task wrote it.
// Owner: run-artifact sink
#[test]
fn a_publish_keeps_a_title_the_channel_already_shows() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join(subagent::RESULT_FILE_NAME);
    let started = RunStatus {
        state: RunState::Starting,
        agent_id: Some("worker".into()),
        ..RunStatus::default()
    };
    subagent::initialize_status(&path, &started).unwrap();
    let (tx, rx) = watch::channel(started.clone());
    let mut sink = RunArtifactSink::continue_from(
        path,
        started,
        None,
        Some(tx.clone()),
        Some(Arc::new(Mutex::new(None))),
        super::JournalStart::New,
    )
    .unwrap();

    // The title task's channel write, after the sink's last look at the slot.
    tx.send_modify(|status| status.title = Some("Review the auth path".into()));
    sink.mark_running("tool: read");
    let running = rx.borrow().clone();
    let sinks_own = sink.status.title.clone();
    sink.finish_ok(Some("done".into()));
    let finished = rx.borrow().clone();

    assert_eq!(
        (
            running.title.as_deref(),
            running.last_activity.as_deref(),
            sinks_own.as_deref(),
            finished.title.as_deref(),
            finished.state,
        ),
        (
            Some("Review the auth path"),
            Some("tool: read"),
            Some("Review the auth path"),
            Some("Review the auth path"),
            RunState::Ok,
        )
    );
}

// Covers: a run that leaves the queue keeps its spawn time, so the elapsed
// time panels and `agents status` show never jumps back on admit.
// Owner: run artifact status.
#[test]
fn a_run_leaving_the_queue_keeps_its_start_time() {
    let mut status = test_identity().queued_status();
    assert!(
        status.started_at.is_some(),
        "a queued run counts from its spawn"
    );
    // Spawned long before it got capacity, so a restamp would show.
    status.started_at = Some(1);

    status.start_now();

    assert_eq!(
        (status.state, status.started_at),
        (RunState::Starting, Some(1))
    );
}

// Covers: after an early exit the parent's clock must stop at the saved finish.
// Owner: run-artifact sink
#[test]
fn dropping_a_run_stops_the_live_clock_at_the_saved_finish() {
    for (activity, expected) in [
        (None, RunState::Stopped),
        (Some("reading"), RunState::Error),
    ] {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join(subagent::RESULT_FILE_NAME);
        let started = test_identity().starting_status();
        subagent::initialize_status(&path, &started).unwrap();
        let (tx, rx) = watch::channel(started.clone());
        let mut sink = RunArtifactSink::continue_from(
            path.clone(),
            started,
            Some(AttachmentEvent::Prompt("prompt".into())),
            Some(tx),
            /*live_title*/ None,
            JournalStart::New,
        )
        .unwrap();
        if let Some(activity) = activity {
            sink.mark_running(activity);
        }
        drop(sink);

        let live = rx.borrow();
        let saved = subagent::read_status(&path).unwrap();
        assert_eq!(live.state, expected);
        assert_eq!(saved.state, expected);
        let end = saved.finished_at.unwrap();
        let elapsed = saved.elapsed_duration(end).unwrap();
        assert_eq!(
            (
                live.finished_at,
                live.elapsed_duration(end + 1),
                live.elapsed_duration(end + 2)
            ),
            (Some(end), Some(elapsed), Some(elapsed))
        );
    }
}
