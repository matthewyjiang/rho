use pretty_assertions::assert_eq;

use super::*;

// Covers: what a stop waited for is told by method, how many calls and when
// the last ended, without those that ended within the grace or only read.
// Otherwise nobody can tell what held a restart.
// Owner: protocol server shutdown.
#[tokio::test(start_paused = true)]
async fn a_close_tells_how_long_it_waited_for_each_method() {
    let in_flight = Arc::new(InFlight::default());
    let track = |method: &str, effect| in_flight.track(method.to_owned(), effect);
    let quick = track("quick", Effect::Changes);
    let read = track("read", Effect::Reads);
    let slow = [track("new", Effect::Changes), track("new", Effect::Changes)];
    let last = track("prune", Effect::Changes);

    let secs = Duration::from_secs;
    let (closing, ()) = tokio::join!(in_flight.abandon_slow_reads(), async { drop(quick) });
    drop(read);
    for (after, ended) in slow.into_iter().map(|new| (4, new)).chain([(50, last)]) {
        // timing-ok: the clock is paused.
        tokio::time::sleep(secs(after)).await;
        drop(ended);
    }

    assert!(closing.is_some());
    assert_eq!(
        in_flight.take_waited().map(|waited| waited.calls),
        Some(BTreeMap::from([
            ("new".to_owned(), (2, secs(9))),
            ("prune".to_owned(), (1, secs(59))),
        ]))
    );
}
