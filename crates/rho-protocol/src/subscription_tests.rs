use pretty_assertions::assert_eq;

use super::*;

fn notice(seq: u64) -> SessionEvent {
    SessionEvent::Notice {
        text: format!("event {seq}"),
    }
}

// Covers: a full backlog reports `Lagged` without waiting and keeps
// reporting it after the subscriber drains, so the client sees no seq gap
// before its detached notification; a dropped subscription reports `Gone`.
// Owner: protocol subscription.
#[tokio::test]
async fn try_publish_reports_lag_and_departure_without_waiting() {
    let (publisher, mut events) = subscription(1, Vec::new());
    assert_eq!(publisher.try_publish(Seq(1), notice(1)), Ok(()));
    assert_eq!(
        publisher.try_publish(Seq(2), notice(2)),
        Err(Published::Lagged)
    );
    assert_eq!(
        events.next().await,
        Some(StreamEvent::new(Seq(1), notice(1)))
    );
    assert_eq!(
        publisher.try_publish(Seq(3), notice(3)),
        Err(Published::Lagged)
    );
    drop(publisher);
    assert_eq!(events.next().await, None);
    assert_eq!(events.reason(), Some(DetachReason::Lagged));

    let (publisher, events) = subscription(1, Vec::new());
    drop(events);
    assert_eq!(
        publisher.try_publish(Seq(1), notice(1)),
        Err(Published::Gone)
    );
}

// Covers: a replay longer than the backlog arrives whole and before every
// live event, and does not count against the backlog.
// Owner: protocol subscription.
#[tokio::test]
async fn the_replay_precedes_live_events_without_using_the_backlog() {
    let replay: Vec<_> = (1..=3).map(|seq| (Seq(seq), notice(seq))).collect();
    let (publisher, mut events) = subscription(1, replay.clone());
    assert_eq!(publisher.try_publish(Seq(4), notice(4)), Ok(()));
    drop(publisher);

    let mut received = Vec::new();
    while let Some(event) = events.next().await {
        received.push(event);
    }
    let mut expected: Vec<_> = replay
        .into_iter()
        .map(|(seq, event)| StreamEvent::new(seq, event))
        .collect();
    expected.push(StreamEvent::new(Seq(4), notice(4)));
    assert_eq!(received, expected);
}

// Covers: a flush or detach while the saved iterator is reading must not
// lose that event, or let a live event overtake the remaining replay.
// Owner: protocol subscription drain.
#[tokio::test]
async fn a_drain_resumes_the_read_interrupted_by_a_flush() {
    let (began, started) = tokio::sync::oneshot::channel();
    let (release, resume) = tokio::sync::oneshot::channel();
    let first = std::iter::once_with(move || {
        began.send(()).unwrap();
        resume.blocking_recv().unwrap();
        (Seq(1), notice(1))
    });
    let (publisher, mut events) = subscription(1, first.chain([(Seq(2), notice(2))]));
    tokio::select! {
        () = async { started.await.unwrap() } => {}
        _ = events.next() => panic!("replayed before the read finished"),
    }
    publisher.try_publish(Seq(3), notice(3)).unwrap();
    publisher.close(DetachReason::DaemonStopping);
    release.send(()).unwrap();
    for seq in 1..=3 {
        let Next::Event(event) = events.drain_next().await else {
            panic!("missing event {seq}")
        };
        assert_eq!(event.seq, Seq(seq));
    }
    assert!(matches!(events.drain_next().await, Next::Ended));
    assert_eq!(events.reason(), Some(DetachReason::DaemonStopping));
}

// Covers: a subscriber disconnecting in a disk read must not leave a worker
// producing a transcript that nobody is reading.
// Owner: protocol replay handoff.
#[tokio::test]
async fn disconnect_during_replay_releases_the_iterator_after_that_read() {
    let (began, started) = tokio::sync::oneshot::channel();
    let (release, resume) = tokio::sync::oneshot::channel();
    let (gone, dropped) = tokio::sync::oneshot::channel::<()>();
    let first = std::iter::once_with(move || {
        began.send(()).unwrap();
        resume.blocking_recv().unwrap();
        (Seq(1), notice(1))
    });
    let second = std::iter::once_with(move || {
        gone.send(()).unwrap();
        (Seq(2), notice(2))
    });
    let (publisher, mut events) = subscription(1, first.chain(second));
    tokio::select! {
        () = async { started.await.unwrap() } => {}
        _ = events.next() => panic!("replayed before the read finished"),
    }
    drop(events);
    assert!(publisher.is_gone());
    release.send(()).unwrap();
    assert!(dropped.await.is_err());
}

// Covers: a stalled writer cannot monopolize the last blocking worker or
// consume the rest of the transcript. A flush must still drain it in order.
// Owner: subscription replay backpressure.
#[test]
fn a_slow_writer_releases_the_renderer_before_the_next_pull() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let (release, resume) = tokio::sync::oneshot::channel();
        let second = std::iter::once_with(move || {
            resume.blocking_recv().unwrap();
            (Seq(2), notice(2))
        });
        let (read, mut reached) = tokio::sync::oneshot::channel();
        let last = std::iter::once_with(move || {
            read.send(()).unwrap();
            (Seq(4), notice(4))
        });
        let replay = std::iter::once((Seq(1), notice(1)))
            .chain(second)
            .chain([(Seq(3), notice(3))])
            .chain(last);
        let (publisher, mut events) = subscription(1, replay);
        drop(publisher);
        assert_eq!(events.next().await.unwrap().seq, Seq(1));
        release.send(()).unwrap();
        tokio::task::spawn_blocking(|| ()).await.unwrap();
        assert!(matches!(
            reached.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        for seq in 2..=4 {
            let Next::Event(event) = events.drain_next().await else {
                panic!("missing event {seq}")
            };
            assert_eq!(event.seq, Seq(seq));
        }
        assert!(matches!(events.drain_next().await, Next::Ended));
    });
}
