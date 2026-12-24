use std::sync::atomic::{AtomicUsize, Ordering};

use pretty_assertions::assert_eq;
use tokio::sync::oneshot;

use super::*;

/// A run that ends with what `end` is sent, counted in `runs`.
fn gated(
    runs: &Arc<AtomicUsize>,
    end: oneshot::Receiver<Result<u32, String>>,
) -> impl FnOnce() -> BoxFuture<'static, Result<u32, String>> {
    let runs = Arc::clone(runs);
    move || {
        runs.fetch_add(1, Ordering::SeqCst);
        async move { end.await.unwrap_or_else(|_| Err("dropped".to_owned())) }.boxed()
    }
}

// Covers: callers that ask while a run is in flight must wait for that run
// and all get its end, a failure too, instead of each running again; the
// next caller after a failure runs again, and a success is kept.
// Owner: single flight.
#[tokio::test]
async fn callers_share_one_run_and_its_failure() {
    share_one_run(SingleFlight::default()).await;
    share_one_run(SingleFlight::stopping_when_unwaited()).await;
}

async fn share_one_run(flight: SingleFlight<u32>) {
    let runs = Arc::new(AtomicUsize::new(0));
    let (fail, failing) = oneshot::channel();
    let (_, unused) = oneshot::channel();
    let (_, unused_too) = oneshot::channel();
    let take = |_: &Arc<u32>| true;
    let failed = async {
        fail.send(Err("hung".to_owned())).unwrap();
    };
    // `join!` polls in order, so all three are waiting before it fails.
    let (first, second, third, ()) = tokio::join!(
        flight.get(take, gated(&runs, failing)),
        flight.get(take, gated(&runs, unused)),
        flight.get(take, gated(&runs, unused_too)),
        failed,
    );
    let failure: Flown<u32> = Err(Arc::from("hung"));
    assert_eq!(
        (first, second, third, runs.load(Ordering::SeqCst)),
        (failure.clone(), failure.clone(), failure, 1),
        "one run, one failure for all"
    );

    let (succeed, succeeding) = oneshot::channel();
    succeed.send(Ok(7)).unwrap();
    let after_failure = flight.get(take, gated(&runs, succeeding)).await;
    let (_, unused) = oneshot::channel();
    let kept = flight.get(take, gated(&runs, unused)).await;
    assert_eq!(
        (after_failure, kept, runs.load(Ordering::SeqCst)),
        (Ok(Arc::new(7)), Ok(Arc::new(7)), 2),
        "a failure is not kept, a success is"
    );
}

// Covers: a run made to stop when unwaited goes on while one caller still
// waits, is dropped with the last one, and does not hold up the next caller.
// Owner: single flight.
#[tokio::test]
async fn an_unwaited_run_stops_with_its_last_caller() {
    let flight = SingleFlight::<u32>::stopping_when_unwaited();
    let runs = Arc::new(AtomicUsize::new(0));
    let take = |_: &Arc<u32>| true;
    // Closed once the run that would receive on it is dropped.
    let (end, ending) = oneshot::channel();
    let (_, unused) = oneshot::channel();
    let mut first = Box::pin(flight.get(take, gated(&runs, ending)));
    let mut second = Box::pin(flight.get(take, gated(&runs, unused)));
    assert!(futures_util::poll!(&mut first).is_pending());
    assert!(futures_util::poll!(&mut second).is_pending());
    drop(first);
    assert!(!end.is_closed(), "the second caller still waits");
    drop(second);
    assert!(end.is_closed(), "nobody waits");

    let (succeed, succeeding) = oneshot::channel();
    succeed.send(Ok(7)).unwrap();
    let next = flight.get(take, gated(&runs, succeeding)).await;
    assert_eq!((next, runs.load(Ordering::SeqCst)), (Ok(Arc::new(7)), 2));
}

// Covers: a run not made to stop goes on once its only caller has left, and
// the next caller gets its value instead of running again.
// Owner: single flight.
#[tokio::test]
async fn an_unwaited_run_finishes_for_the_next_caller() {
    let flight = SingleFlight::<u32>::default();
    let runs = Arc::new(AtomicUsize::new(0));
    let take = |_: &Arc<u32>| true;
    let (succeed, succeeding) = oneshot::channel();
    let mut only = Box::pin(flight.get(take, gated(&runs, succeeding)));
    assert!(futures_util::poll!(&mut only).is_pending());
    drop(only);
    succeed
        .send(Ok(7))
        .expect("the run still waits for its end");

    let (_, unused) = oneshot::channel();
    let next = flight.get(take, gated(&runs, unused)).await;
    assert_eq!((next, runs.load(Ordering::SeqCst)), (Ok(Arc::new(7)), 1));
}
