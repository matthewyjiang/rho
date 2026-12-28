use std::{hint::spin_loop, sync::Barrier, thread};

use tokio::sync::oneshot::error::TryRecvError;

use super::*;

/// How many threads race a fence against the release, each with a partner.
/// More than the cores, as a fence is stranded when its thread is put aside
/// halfway through sending it.
const RACERS: usize = 24;
/// How often each does. With the receiver only dropped, at least 48 of these
/// 24,000 races stranded their fence, in 10 runs on 24 cores and 10 on 4.
const RACES: u32 = 1_000;

// Covers: a fence sent as the connection closes never returns, so the
// terminal that waits for it stops taking keys.
// Owner: daemon connection
#[test]
fn a_fence_sent_as_the_connection_closes_is_let_go() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .expect("a runtime");
    let race = |delay: u32| {
        let (fences, receiver) = mpsc::unbounded_channel();
        let start = Barrier::new(2);
        thread::scope(|scope| {
            let released = scope.spawn(|| {
                start.wait();
                (0..delay).for_each(|_| spin_loop());
                runtime.block_on(release_fences(receiver));
            });
            start.wait();
            let (done, mut fenced) = oneshot::channel();
            // Refused once the channel closed, which lets go of it too.
            let _ = fences.send(done);
            released.join().expect("the release does not panic");
            // `fences` lives on, as a `Link` does.
            fenced.try_recv()
        })
    };
    let stranded: usize = thread::scope(|scope| {
        let racers: Vec<_> = (0..RACERS)
            .map(|_| {
                scope.spawn(|| {
                    (0..RACES)
                        .filter(|run| race(run % 64) == Err(TryRecvError::Empty))
                        .count()
                })
            })
            .collect();
        racers
            .into_iter()
            .map(|racer| racer.join().expect("no racer panics"))
            .sum()
    });
    assert_eq!(stranded, 0, "fences nobody will ever answer");
}
