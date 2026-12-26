use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

use pretty_assertions::assert_eq;

use super::{Late, Progress, Waited, Walk, Walks};

/// Only a failing test waits this long.
const FAILS_AFTER: Duration = Duration::from_secs(60);
const AT_ONCE: Duration = Duration::ZERO;

/// Walks that say when they begin and end as the test says.
struct Held {
    walk: Walk,
    began: Receiver<()>,
    end: Sender<anyhow::Result<()>>,
}

fn held() -> Held {
    let (say_began, began) = mpsc::channel();
    let (end, ends) = mpsc::channel::<anyhow::Result<()>>();
    let (say_began, ends) = (Mutex::new(say_began), Mutex::new(ends));
    let walk: Walk = Arc::new(move |_: &Progress| {
        say_began.lock().unwrap().send(()).unwrap();
        let end = ends.lock().unwrap().recv();
        end.expect("the test ends each walk it begins")
    });
    Held { walk, began, end }
}

fn told() -> (Late, Arc<AtomicUsize>) {
    let told = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&told);
    let late: Late = Arc::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
    });
    (late, told)
}

fn compared(walks: Walks) -> Arc<Walks> {
    walks.compared_all();
    Arc::new(walks)
}

// Covers: every list of a cold disk walked it by itself, and waited for it.
// One walk serves the lists that asked before it began, at the same time as
// none other, and a list that comes during it waits for the next.
// Owner: session index walk
#[test]
fn lists_share_one_walk_at_a_time() {
    let walks = compared(Walks::default());
    let held = held();
    let (late, _) = told();
    let list = |within| walks.wait(&held.walk, within, &late).unwrap();

    assert_eq!(list(AT_ONCE), Waited::InTime);
    held.began.recv_timeout(FAILS_AFTER).unwrap();
    // The first walk may have passed what these ask for.
    assert_eq!([list(AT_ONCE), list(AT_ONCE)], [Waited::InTime; 2]);
    assert_eq!(walks.lock().running.len(), 1);

    // One end for each walk there can be: a third begins if the second did
    // before this list asked.
    for _ in 0..3 {
        held.end.send(Ok(())).unwrap();
    }
    assert_eq!(list(FAILS_AFTER), Waited::Whole);
}

// Covers: rows no walk has compared with the files yet can lack any number of
// sessions, so the first list waits, however long it takes.
// Owner: session index walk
#[test]
fn the_first_list_waits_for_its_walk() {
    let walks = Arc::new(Walks::default());
    let held = held();
    let (late, _) = told();
    thread::scope(|scope| {
        let first = scope.spawn(|| walks.wait(&held.walk, AT_ONCE, &late).unwrap());
        held.began.recv_timeout(FAILS_AFTER).unwrap();
        held.end.send(Ok(())).unwrap();
        assert_eq!(first.join().unwrap(), Waited::Whole);
    });
}

// Covers: what a list answered without its walk lacked would stay missing.
// It is told of every such session until a walk that began after it asked has
// ended, and not after: a notice brings a list, whose walk finds nothing.
// Owner: session index walk
#[test]
fn a_list_that_did_not_wait_is_told_until_its_walk_ends() {
    let walks = compared(Walks::default());
    let held = held();
    let (late, told) = told();
    let mut counts = Vec::new();
    let mut found = || {
        walks.found_mislisted();
        counts.push(told.load(Ordering::Relaxed));
    };

    found();
    walks.wait(&held.walk, AT_ONCE, &late).unwrap();
    held.began.recv_timeout(FAILS_AFTER).unwrap();
    walks.wait(&held.walk, AT_ONCE, &late).unwrap();
    found();
    held.end.send(Ok(())).unwrap();
    // The first walk ended, not the one the second list asked for.
    held.began.recv_timeout(FAILS_AFTER).unwrap();
    found();
    held.end.send(Ok(())).unwrap();
    while !walks.is_idle() {
        thread::yield_now();
    }
    found();

    assert_eq!(counts, [0, 1, 2, 2]);
}

// Covers: a walk that hangs, fails or panics must not end walks for good.
// Owner: session index walk
#[test]
fn no_walk_that_goes_wrong_holds_up_the_next() {
    // Every walk counts as stalled at once.
    let walks = compared(Walks::stalling_after(Duration::ZERO));
    let (late, _) = told();
    let hung = held();
    assert_eq!(
        walks.wait(&hung.walk, AT_ONCE, &late).unwrap(),
        Waited::InTime
    );
    hung.began.recv_timeout(FAILS_AFTER).unwrap();

    let fails: Walk = Arc::new(|_: &Progress| -> anyhow::Result<()> { anyhow::bail!("no disk") });
    let panics: Walk = Arc::new(|_: &Progress| -> anyhow::Result<()> { panic!("as told") });
    let ends: Walk = Arc::new(|_: &Progress| -> anyhow::Result<()> { Ok(()) });
    let outcomes = [
        ("Err(no disk)", fails),
        ("Err(the walk over the saved sessions panicked)", panics),
        ("Ok(Whole)", ends),
    ];
    for (expected, walk) in outcomes {
        let shown = match walks.wait(&walk, FAILS_AFTER, &late) {
            Ok(waited) => format!("Ok({waited:?})"),
            Err(error) => format!("Err({error})"),
        };
        assert_eq!(shown, expected);
    }
    hung.end.send(Ok(())).unwrap();
}
