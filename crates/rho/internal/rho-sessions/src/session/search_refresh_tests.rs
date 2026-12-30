use std::sync::Barrier;

use pretty_assertions::assert_eq;
use rho_providers::model::Message;
use tempfile::TempDir;

use super::*;
use crate::{
    app::row_locations,
    session::{index::RootSpelling, Session},
};

// Covers: a search waiting for all of a long refresh, or not saying that it
// didn't; a cancelled one waiting on; and a refresh that ends with its search,
// so that the next one reads it all again.
// Owner: search index refresh.
#[test]
fn a_search_leaves_a_long_refresh_running() {
    static READING: Barrier = Barrier::new(2);
    let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    let first = CancellationToken::new();
    let search = |patience, locate, cancellation: &CancellationToken| {
        up_to_date_within(
            patience,
            root.path(),
            /*reconcile*/ false,
            locate,
            cancellation,
        )
    };
    let held: Locate = |rows| {
        READING.wait();
        READING.wait();
        row_locations(rows)
    };

    // The first build, for which no other search would wait.
    search(PATIENCE, row_locations, &first).unwrap();
    session.append_message(&Message::user_text("late")).unwrap();
    let (_, behind) = search(Duration::ZERO, held, &first).unwrap();
    assert!(behind.may_miss_recent);
    READING.wait();
    first.cancel();
    assert!(search(PATIENCE, row_locations, &first).is_err());
    READING.wait();

    let (connection, refresh) = search(PATIENCE, row_locations, &CancellationToken::new()).unwrap();
    assert_eq!((refresh.may_miss_recent, refresh.indexing), (false, false));
    assert_eq!(refresh.files_updated, 0, "the first one read it");
    let messages = connection.query_row("select count(*) from evidence", [], |row| row.get(0));
    assert_eq!(messages, Ok(1));
}

// Covers: the first build ending once its search has left, at the first rest,
// so that a large store is never indexed; or one that takes the disk without
// a rest.
// Owner: search index refresh.
#[test]
fn the_first_build_goes_on_when_its_search_has_left() {
    static READING: Barrier = Barrier::new(2);
    let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    session.append_message(&Message::user_text("kept")).unwrap();
    let held: Locate = |rows| {
        READING.wait();
        READING.wait();
        row_locations(rows)
    };

    let (connection, left) = up_to_date_within(
        Duration::ZERO,
        root.path(),
        /*reconcile*/ false,
        held,
        &CancellationToken::new(),
    )
    .unwrap();
    READING.wait();
    assert!(left.indexing);
    let reading = Instant::now();
    // timing-ok: how long the file takes, which the rest is measured by.
    std::thread::sleep(Duration::from_millis(50));
    let (took, read) = (reading.elapsed(), Instant::now());
    READING.wait();
    drop(turns_of(RootSpelling::of(root.path()).stored_root()).lock());
    // timing-ok: the rest itself is tested, by its least length only.
    assert!(read.elapsed() >= took * 3);

    let is_built = "select exists(select 1 from cursor)";
    assert_eq!(
        connection.query_row(is_built, [], |row| row.get(0)),
        Ok(true)
    );
}

// Covers: each search of an index that is first built, for hours on a large
// store, waiting for that in vain; or one giving up on a short refresh.
// Owner: search index refresh.
#[test]
fn only_the_first_build_is_not_waited_for() {
    let root = TempDir::new().unwrap();
    let connection = search_index::open(root.path()).unwrap();
    let waits = || {
        !turn_patience(&connection, /*reconcile*/ false)
            .unwrap()
            .is_zero()
    };

    let before = waits();
    up_to_date(
        root.path(),
        /*reconcile*/ false,
        row_locations,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!((before, waits()), (false, true));
}

// Covers: a search that asks for a reconcile waiting for hours behind others'
// long ones, or leaving a thread that still waits; and each of many at once
// looking at every file again.
// Owner: search index refresh.
#[test]
fn reconciles_at_once_share_one_and_none_waits_without_end() {
    let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let _session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    let turns = turns_of(RootSpelling::of(root.path()).stored_root());
    let reconcile = |patience, cancellation: &CancellationToken| {
        up_to_date_within(
            patience,
            root.path(),
            /*reconcile*/ true,
            row_locations,
            cancellation,
        )
        .map(|(_, refresh)| refresh)
    };
    let live = CancellationToken::new();
    let idle = Arc::strong_count(&turns);
    let wait_for_waiting = |threads| {
        let started = Instant::now();
        while Arc::strong_count(&turns) != idle + threads {
            // timing-ok: only ends a wait that would never end
            assert!(started.elapsed() < PATIENCE, "not {threads} waiting");
            std::thread::yield_now();
        }
    };

    let under_way = turns.lock().unwrap();
    std::thread::scope(|scope| {
        let cancelled = CancellationToken::new();
        let search = scope.spawn({
            let cancelled = cancelled.clone();
            move || reconcile(PATIENCE, &cancelled).is_err()
        });
        wait_for_waiting(1);
        cancelled.cancel();
        assert!(search.join().unwrap());
        wait_for_waiting(0);

        let searches = [(); 5].map(|()| scope.spawn(|| reconcile(PATIENCE, &live).unwrap()));
        wait_for_waiting(5);
        drop(under_way);
        let found = searches.map(|search| search.join().unwrap());
        assert!(found.iter().all(|refresh| refresh.reconciled));
        let checked: usize = found.iter().map(|refresh| refresh.files_checked).sum();
        assert_eq!(checked, 1, "one looked at the only file for all");
    });

    let _under_way = turns.lock().unwrap();
    let late = reconcile(Duration::ZERO, &live).unwrap();
    assert_eq!((late.may_miss_recent, late.reconciled), (true, false));
}

// Covers: a query going on for minutes after its search was cancelled or its
// time was up.
// Owner: search index refresh.
#[test]
fn a_query_ends_with_its_time_or_a_cancel() {
    const ENDLESS: &str =
        "with recursive n(i) as (select 1 union all select i+1 from n) select max(i) from n";
    let root = TempDir::new().unwrap();
    let cancellation = CancellationToken::new();
    let (mut connection, _) = up_to_date(
        root.path(),
        /*reconcile*/ false,
        row_locations,
        &cancellation,
    )
    .unwrap();
    let is_ended = |connection: &Connection| {
        let error = connection.query_row(ENDLESS, [], |_| Ok(())).unwrap_err();
        // Told as why, not as SQLite says it.
        why_ended(error.into())
            .downcast_ref::<rusqlite::Error>()
            .is_none()
    };

    cancellation.cancel();
    assert!(is_ended(&connection));
    end_queries(&mut connection, Duration::ZERO, &CancellationToken::new()).unwrap();
    assert!(is_ended(&connection));
}
