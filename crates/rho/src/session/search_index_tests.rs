use std::{cell::RefCell, sync::mpsc, time::Duration};

use pretty_assertions::assert_eq;
use rho_protocol::{MessageId, ToolCallId};
use rho_providers::model::Message;
use tempfile::TempDir;

use super::*;
use crate::{app::row_locations, session::Session};

struct MigrationWait {
    blocked: mpsc::Sender<()>,
    resume: mpsc::Receiver<()>,
}

/// How long either side of the migration rendezvous waits before failing.
const RENDEZVOUS_TRIPWIRE: Duration = Duration::from_secs(30);

thread_local! {
    static MIGRATION_WAIT: RefCell<Option<MigrationWait>> = const { RefCell::new(None) };
}

// Covers: a waiting opener must not invalidate evidence rebuilt by the first
// migration. Owner: search index SQLite migration, with actual lock contention.
#[test]
fn concurrent_migration_preserves_rebuilt_cache() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    session
        .append_message(&Message::user_text("migrationneedle"))
        .unwrap();
    let cancellation = CancellationToken::new();
    let mut first = open(root.path()).unwrap();
    refresh(
        &mut first,
        root.path(),
        /*reconcile*/ false,
        row_locations,
        &cancellation,
    )
    .unwrap();
    first.pragma_update(None, "user_version", 1).unwrap();
    let (blocked_tx, blocked_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let lock = first
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let root = root.path();
        let second = scope.spawn(move || {
            MIGRATION_WAIT.with(|wait| {
                *wait.borrow_mut() = Some(MigrationWait {
                    blocked: blocked_tx,
                    resume: resume_rx,
                });
            });
            let mut connection = Connection::open(root.join("search.sqlite3")).unwrap();
            connection
                .busy_handler(Some(|_| {
                    MIGRATION_WAIT.with(|wait| {
                        let Some(wait) = wait.borrow_mut().take() else {
                            return false;
                        };
                        // The tripwire is only a failure bound. Channels, not
                        // elapsed time, order the migration.
                        wait.blocked.send(()).is_ok()
                            && wait.resume.recv_timeout(RENDEZVOUS_TRIPWIRE).is_ok()
                    })
                }))
                .unwrap();
            migrate(&mut connection).unwrap();
            refresh(
                &mut connection,
                root,
                /*reconcile*/ false,
                row_locations,
                &CancellationToken::new(),
            )
            .unwrap()
        });
        blocked_rx
            .recv_timeout(RENDEZVOUS_TRIPWIRE)
            .expect("the second opener never blocked on the migration lock");
        lock.rollback().unwrap();
        migrate(&mut first).unwrap();
        let rebuilt = refresh(
            &mut first,
            root,
            /*reconcile*/ false,
            row_locations,
            &cancellation,
        )
        .unwrap();
        assert_eq!(rebuilt.files_updated, 1);
        resume_tx.send(()).unwrap();
        let warm = second.join().unwrap();
        assert_eq!(
            (warm.reconciled, warm.files_checked, warm.bytes_read),
            (false, 0, 0)
        );
        assert_eq!(
            first
                .query_row(
                    "select count(*) from evidence_fts where evidence_fts match 'migrationneedle'",
                    [],
                    |row| row.get::<_, usize>(0)
                )
                .unwrap(),
            1
        );
    });
}

// Covers: the cache is rewritten only when both the absolute and relative
// free-space thresholds hold. Owner: search index vacuum policy.
#[test]
fn vacuum_requires_both_free_space_thresholds() {
    const MIB: u64 = 1024 * 1024;
    let pages = |total_mib: u64, free_mib: u64| Pages {
        size: 4096,
        total: total_mib * MIB / 4096,
        free: free_mib * MIB / 4096,
    };
    let cases = [
        ("small cache, mostly free", pages(60, 40), false),
        ("large cache, small fraction free", pages(1000, 100), false),
        ("both thresholds at the boundary", pages(200, 50), true),
        ("observed bloated cache", pages(331, 165), true),
    ];
    let actual: Vec<_> = cases
        .iter()
        .map(|(name, pages, _)| (*name, pages.worth_vacuuming(VACUUM_MIN_FREE_BYTES)))
        .collect();
    let expected: Vec<_> = cases.iter().map(|(name, _, want)| (*name, *want)).collect();
    assert_eq!(actual, expected);
}

// Covers: deleted sessions leave freed pages that only VACUUM returns to the
// OS, without losing surviving evidence. Owner: search index compaction
// against a real SQLite file.
#[test]
fn vacuum_returns_deleted_session_pages_to_the_filesystem() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let cancellation = CancellationToken::new();
    let filler = "evidence ".repeat(64 * 1024);
    let sessions: Vec<_> = (0..4)
        .map(|index| {
            let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
            session
                .append_message(&Message::user_text(format!("vacuumneedle{index} {filler}")))
                .unwrap();
            session
        })
        .collect();
    let mut connection = open(root.path()).unwrap();
    refresh(
        &mut connection,
        root.path(),
        /*reconcile*/ false,
        row_locations,
        &cancellation,
    )
    .unwrap();
    for session in &sessions[1..] {
        fs::remove_file(session.path()).unwrap();
    }
    // Real refreshes vacuum past 50 MiB free; this cache stays below that.
    refresh(
        &mut connection,
        root.path(),
        /*reconcile*/ true,
        row_locations,
        &cancellation,
    )
    .unwrap();
    // Flush WAL frames so the file size reflects every allocated page.
    connection
        .query_row("pragma wal_checkpoint(truncate)", [], |_| Ok(()))
        .unwrap();
    let database = root.path().join("search.sqlite3");
    let bloated = Pages::read(&connection).unwrap();
    assert_eq!(
        fs::metadata(&database).unwrap().len(),
        bloated.total * bloated.size
    );
    assert!(bloated.worth_vacuuming(/*min_free_bytes*/ 0));

    vacuum_if_bloated(&connection, /*min_free_bytes*/ 0).unwrap();

    let vacuumed = Pages::read(&connection).unwrap();
    assert_eq!(
        (
            vacuumed.free,
            vacuumed.total,
            fs::metadata(&database).unwrap().len()
        ),
        (
            0,
            bloated.total - bloated.free,
            (bloated.total - bloated.free) * bloated.size
        )
    );
    assert_eq!(
        connection
            .query_row(
                "select count(*) from evidence_fts where evidence_fts match 'vacuumneedle0'",
                [],
                |row| row.get::<_, usize>(0)
            )
            .unwrap(),
        1
    );
}

// Covers: evidence an older schema indexed from a session whose header is
// format 1-3 must not stay searchable once rho refuses to open that session,
// even though the file's size and mtime still match the cached stamp.
// Owner: search index SQLite migration.
#[test]
fn schema_upgrade_drops_evidence_from_pre_tree_sessions() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    session
        .append_message(&Message::user_text("pretreeneedle"))
        .unwrap();
    let cancellation = CancellationToken::new();
    let matches = |connection: &Connection| {
        connection
            .query_row(
                "select count(*) from evidence_fts where evidence_fts match 'pretreeneedle'",
                [],
                |row| row.get::<_, usize>(0),
            )
            .unwrap()
    };
    let mut connection = open(root.path()).unwrap();
    refresh(
        &mut connection,
        root.path(),
        /*reconcile*/ false,
        row_locations,
        &cancellation,
    )
    .unwrap();
    assert_eq!(matches(&connection), 1);

    // The cache an earlier rho 3 left: schema 4, with evidence from a file
    // whose header (same size, same mtime) declares format 2.
    let modified = fs::metadata(session.path()).unwrap().modified().unwrap();
    let transcript = fs::read_to_string(session.path()).unwrap();
    fs::write(
        session.path(),
        transcript.replacen("\"version\":5", "\"version\":2", 1),
    )
    .unwrap();
    fs::File::options()
        .write(true)
        .open(session.path())
        .unwrap()
        .set_modified(modified)
        .unwrap();
    connection.pragma_update(None, "user_version", 4).unwrap();
    drop(connection);

    let mut connection = open(root.path()).unwrap();
    refresh(
        &mut connection,
        root.path(),
        /*reconcile*/ false,
        row_locations,
        &cancellation,
    )
    .unwrap();
    assert_eq!(matches(&connection), 0);
}

// Covers: a transcript that does not load is not indexed, and is not read
// again on every refresh, which a search runs before each query, until it
// changes. Owner: search index refresh.
#[test]
fn a_transcript_that_does_not_load_is_read_once() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    session
        .append_message(&Message::user_text("brokenneedle"))
        .unwrap();
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(session.path())
        .unwrap();
    std::io::Write::write_all(&mut file, b"{\"type\":\"node\",\n").unwrap();
    let cancellation = CancellationToken::new();
    let mut connection = open(root.path()).unwrap();
    let report = |refresh: Refresh| {
        (
            refresh.files_checked,
            refresh.files_updated,
            refresh.skipped_files,
            refresh.omitted_records,
        )
    };

    let first = refresh(
        &mut connection,
        root.path(),
        /*reconcile*/ false,
        row_locations,
        &cancellation,
    )
    .unwrap();
    let second = refresh(
        &mut connection,
        root.path(),
        /*reconcile*/ false,
        row_locations,
        &cancellation,
    )
    .unwrap();

    let matches: usize = connection
        .query_row(
            "select count(*) from evidence_fts where evidence_fts match 'brokenneedle'",
            [],
            |row| row.get(0),
        )
        .unwrap();

    assert_eq!(
        (report(first), report(second), matches),
        ((1, 1, 0, 1), (0, 0, 0, 1), 0)
    );
}

// Covers: a transcript whose read failed, as on a full or unmounted disk,
// is read again once reads work, not cached as one that does not load, and
// the index reports itself incomplete meanwhile, which a daemon search
// answers as `indexing`. Owner: search index refresh.
#[cfg(unix)]
#[test]
fn a_transcript_whose_read_failed_is_read_again() {
    use std::os::unix::fs::PermissionsExt;

    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    session
        .append_message(&Message::user_text("retryneedle"))
        .unwrap();
    let readable = |mode| fs::set_permissions(session.path(), fs::Permissions::from_mode(mode));
    readable(0o000).unwrap();
    // Root or CAP_DAC_OVERRIDE can still open 0o000 files; skip if this process can.
    if fs::File::open(session.path()).is_ok() {
        readable(0o600).unwrap();
        return;
    }
    let cancellation = CancellationToken::new();
    let mut connection = open(root.path()).unwrap();
    let state = |connection: &mut Connection| {
        refresh(
            connection,
            root.path(),
            /*reconcile*/ false,
            row_locations,
            &cancellation,
        )
        .unwrap();
        let matches: usize = connection
            .query_row(
                "select count(*) from evidence_fts where evidence_fts match 'retryneedle'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        (complete(connection).unwrap(), matches)
    };

    let failed = state(&mut connection);
    readable(0o600).unwrap();
    let recovered = state(&mut connection);

    assert_eq!((failed, recovered), ((false, 0), (true, 1)));
}

// Covers: which indexing failures a later refresh retries: failed reads and
// a transcript that changed while read, wrapped or not, but not a
// transcript that is malformed, text that is not UTF-8 included, which
// would otherwise keep a search `indexing` for good. Owner: search index
// refresh.
#[test]
fn only_failed_reads_and_changes_are_retried() {
    use std::io::{Error, ErrorKind};

    let cases: [(&str, anyhow::Error, bool); 6] = [
        (
            "failed read",
            Error::from(ErrorKind::PermissionDenied).into(),
            true,
        ),
        (
            "failed read with context",
            anyhow::Error::from(Error::from(ErrorKind::Other)).context("loading"),
            true,
        ),
        ("changed while read", ChangedWhileRead.into(), true),
        (
            "not UTF-8",
            Error::from(ErrorKind::InvalidData).into(),
            false,
        ),
        (
            "malformed record",
            serde_json::from_str::<serde_json::Value>("{")
                .unwrap_err()
                .into(),
            false,
        ),
        (
            "invalid header",
            anyhow::anyhow!("missing session header"),
            false,
        ),
    ];

    let actual: Vec<_> = cases
        .iter()
        .map(|(name, error, _)| (*name, transient(error)))
        .collect();
    let expected: Vec<_> = cases
        .iter()
        .map(|(name, _, retried)| (*name, *retried))
        .collect();
    assert_eq!(actual, expected);
}

fn refreshed(connection: &mut Connection, root: &Path, locate: Locate) -> anyhow::Result<Refresh> {
    refresh(
        connection,
        root,
        /*reconcile*/ false,
        locate,
        &CancellationToken::new(),
    )
}

/// Logs the text of each evidence row `connection` deletes (`-`) or inserts
/// (`+`) from now on, for [`writes`].
fn log_writes(connection: &Connection) {
    connection
        .execute_batch(
            "create temp table log (entry text);
             create temp trigger log_insert after insert on main.evidence begin
                 insert into log values('+' || new.text);
             end;
             create temp trigger log_delete after delete on main.evidence begin
                 insert into log values('-' || old.text);
             end;",
        )
        .unwrap();
}

/// The writes logged since the last call.
fn writes(connection: &Connection) -> Vec<String> {
    connection
        .prepare("delete from log returning entry")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn matching(connection: &Connection, word: &str) -> usize {
    connection
        .query_row(
            "select count(*) from evidence_fts where evidence_fts match ?1",
            [word],
            |row| row.get(0),
        )
        .unwrap()
}

// Covers: a refresh of a transcript that gained a message must write that
// message only, not every row of the transcript again. Owner: search index
// refresh.
#[test]
fn an_append_writes_only_the_new_message() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    for text in ["one", "two"] {
        session.append_message(&Message::user_text(text)).unwrap();
    }
    let mut connection = open(root.path()).unwrap();
    log_writes(&connection);

    refreshed(&mut connection, root.path(), row_locations).unwrap();
    let built = writes(&connection);
    session
        .append_message(&Message::user_text("three"))
        .unwrap();
    refreshed(&mut connection, root.path(), row_locations).unwrap();
    let appended = writes(&connection);

    assert_eq!(
        (built, appended),
        (strings(&["+one", "+two"]), strings(&["+three"]))
    );
}

fn strings(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| (*text).to_owned()).collect()
}

type Columns = (
    String,
    String,
    String,
    usize,
    Option<(String, String)>,
    Option<u64>,
);

fn columns(evidence: &Evidence) -> Columns {
    let at = evidence.at.as_ref().map(|at| match at {
        SearchLocation::Message { id } => ("message".to_owned(), id.to_string()),
        SearchLocation::ToolCall { id } => ("tool_call".to_owned(), id.to_string()),
        other => panic!("no column for {other:?}"),
    });
    (
        evidence.anchor.clone(),
        evidence.role.to_owned(),
        evidence.text.clone(),
        evidence.omitted_blocks,
        at,
        evidence.saved_at,
    )
}

fn stored_rows(connection: &Connection) -> Vec<Columns> {
    connection
        .prepare(
            "select anchor,role,text,omitted,at_kind,at_id,saved_at from evidence order by rowid",
        )
        .unwrap()
        .query_map([], |row| {
            let at = row.get::<_, Option<String>>(4)?.zip(row.get(5)?);
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                at,
                row.get(6)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

// Covers: the rows an update keeps must equal the new evidence in every
// column, and rowids must stay in transcript order, which a read's next and
// previous anchors follow. Owner: search index evidence rows.
#[test]
fn an_update_rewrites_evidence_from_the_first_difference() {
    let root = TempDir::new().unwrap();
    let row = |text: &str| Evidence {
        anchor: format!("anchor {text}"),
        role: "user",
        text: text.to_owned(),
        omitted_blocks: 0,
        at: Some(SearchLocation::Message {
            id: MessageId::new("m"),
        }),
        saved_at: Some(1),
    };
    let before = [row("a"), row("b"), row("c")];
    let with_b = |change: fn(&mut Evidence)| {
        let mut after = before.clone();
        change(&mut after[1]);
        after.to_vec()
    };
    let tail = &["-b", "-c", "+b", "+c"][..];
    let cases = [
        ("unchanged", before.to_vec(), &[][..]),
        ("shorter", before[..2].to_vec(), &["-c"][..]),
        (
            "inserted",
            vec![row("a"), row("x"), row("b"), row("c")],
            &["-b", "-c", "+x", "+b", "+c"][..],
        ),
        ("anchor", with_b(|b| b.anchor = "other".into()), tail),
        ("role", with_b(|b| b.role = "assistant"), tail),
        (
            "text",
            with_b(|b| b.text = "y".into()),
            &["-b", "-c", "+y", "+c"][..],
        ),
        ("omitted", with_b(|b| b.omitted_blocks = 1), tail),
        ("saved_at", with_b(|b| b.saved_at = None), tail),
        (
            "at_id",
            with_b(|b| {
                b.at = Some(SearchLocation::Message {
                    id: MessageId::new("other"),
                });
            }),
            tail,
        ),
        (
            "at_kind",
            with_b(|b| {
                b.at = Some(SearchLocation::ToolCall {
                    id: ToolCallId::new("m"),
                });
            }),
            tail,
        ),
    ];
    let mut connection = open(root.path()).unwrap();
    log_writes(&connection);
    for (name, after, expected) in cases {
        let transaction = begin(&mut connection).unwrap();
        transaction
            .execute(
                "insert into files values('key','','','','','',0,'',0,1)",
                [],
            )
            .unwrap();
        search_evidence::write(&transaction, "key", &before).unwrap();
        writes(&transaction);

        search_evidence::write(&transaction, "key", &after).unwrap();

        assert_eq!(writes(&transaction), strings(expected), "{name}");
        assert_eq!(
            stored_rows(&transaction),
            after.iter().map(columns).collect::<Vec<_>>(),
            "{name}"
        );
        transaction.rollback().unwrap();
    }
}

thread_local! {
    /// What [`locate_meanwhile`] runs, once, while a refresh holds a transcript
    /// it has loaded and not yet written.
    static MEANWHILE: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

fn locate_meanwhile(rows: &[ProjectedMessage]) -> Vec<Option<SearchLocation>> {
    if let Some(meanwhile) = MEANWHILE.with(|meanwhile| meanwhile.borrow_mut().take()) {
        meanwhile();
    }
    row_locations(rows)
}

// Covers: a refresh reading a transcript must not hold the write lock, or
// other refreshes fail on their busy timeout; and what others do meanwhile
// must not lose evidence. A newer read another refresh finished stands, and
// a transcript that changed under the read keeps its earlier evidence until
// it is read again. Refreshes in this process wait their turn instead, or
// each search at once would hold its own parsed copy in memory. Owner:
// search index refresh.
#[test]
fn others_write_while_a_transcript_is_read() {
    enum Meanwhile {
        TakesTheLock,
        SavesAndRefreshes,
        Saves,
    }
    let cases = [
        (Meanwhile::TakesTheLock, (true, [1, 1, 0])),
        (Meanwhile::SavesAndRefreshes, (true, [1, 1, 1])),
        (Meanwhile::Saves, (false, [1, 0, 0])),
    ];
    for (meanwhile, expected) in cases {
        let root = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
        let save = |text| session.append_message(&Message::user_text(text)).unwrap();
        let mut connection = open(root.path()).unwrap();
        save("firstneedle");
        refreshed(&mut connection, root.path(), row_locations).unwrap();
        save("secondneedle");

        let (done, ran) = mpsc::channel();
        let (path, other) = (root.path().to_owned(), session.clone());
        MEANWHILE.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                assert!(TURN.try_lock().is_err(), "others here could read it too");
                let mut peer = open(&path).unwrap();
                // Fail at once on a held lock.
                peer.busy_timeout(Duration::ZERO).unwrap();
                let save = || {
                    other
                        .append_message(&Message::user_text("thirdneedle"))
                        .unwrap();
                };
                match meanwhile {
                    Meanwhile::TakesTheLock => {
                        begin(&mut peer).unwrap();
                    }
                    Meanwhile::SavesAndRefreshes => {
                        save();
                        // As another process does: this one's wait their turn.
                        let spelling = RootSpelling::of(&path);
                        refresh_file(
                            &mut peer,
                            spelling.stored_root(),
                            &spelling.to_stored(other.path()),
                            row_locations,
                            &CancellationToken::new(),
                            &mut Refresh::default(),
                        )
                        .unwrap();
                    }
                    Meanwhile::Saves => save(),
                }
                done.send(()).unwrap();
            }));
        });
        refreshed(&mut connection, root.path(), locate_meanwhile).unwrap();
        ran.try_recv().expect("the refresh read no transcript");

        assert_eq!(
            (
                complete(&connection).unwrap(),
                ["firstneedle", "secondneedle", "thirdneedle"]
                    .map(|word| matching(&connection, word))
            ),
            expected
        );
    }
}

// Covers: what every search asks of the session table must not read a row for
// each session, on a store with many. Owner: search index SQLite schema.
#[test]
fn a_search_looks_sessions_up_instead_of_reading_them_all() {
    let root = TempDir::new().unwrap();
    let mut connection = open(root.path()).unwrap();
    refreshed(&mut connection, root.path(), row_locations).unwrap();
    connection
        .execute_batch(
            "with recursive n(i) as (select 1 union all select i+1 from n where i<2000)
             insert into files select i,i,i,'','','',0,'',0,1 from n",
        )
        .unwrap();

    for (sql, parameters) in [
        (PATH_ENDS_SQL, &[][..]),
        (OMITTED_SQL, &[]),
        (crate::session::search::CURRENT_KEY_SQL, &["7"]),
    ] {
        let plan: Vec<String> = connection
            .prepare(&format!("explain query plan {sql}"))
            .unwrap()
            .query_map(rusqlite::params_from_iter(parameters), |row| {
                row.get("detail")
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let reads: Vec<_> = plan.iter().filter(|step| step.contains(" files")).collect();
        assert!(
            !reads.is_empty() && reads.iter().all(|step| step.starts_with("SEARCH")),
            "{sql}: {plan:?}"
        );
    }
}

thread_local! {
    /// What a refresh's wait for the write lock runs, once.
    static BEFORE_LOCK: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

// Covers: a transcript that changes after a refresh looked at it, and before
// that refresh has the write lock, must stay due for another read, which
// another process may have left to it. Owner: search index refresh.
#[test]
fn what_was_seen_before_the_lock_is_checked_under_it() {
    let outcomes = ["unchanged", "new", "missing"].map(|seen| {
        let root = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
        session
            .append_message(&Message::user_text("firstneedle"))
            .unwrap();
        let mut connection = open(root.path()).unwrap();
        if seen != "new" {
            refreshed(&mut connection, root.path(), row_locations).unwrap();
        }
        let spelling = RootSpelling::of(root.path());
        let path = spelling.to_stored(session.path()).into_owned();
        let mut grown = fs::read(&path).unwrap();
        grown.push(b'\n');
        if seen == "missing" {
            fs::remove_file(&path).unwrap();
        }

        // Another process has the lock. While this refresh waits for it, the
        // transcript grows, and the other fails to read it.
        let peer = open(root.path()).unwrap();
        peer.execute_batch("begin immediate").unwrap();
        let changed = path.clone();
        BEFORE_LOCK.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                fs::write(&changed, grown).unwrap();
                peer.execute(
                    "insert into pending values(?1,1)",
                    [changed.to_string_lossy()],
                )
                .unwrap();
                peer.execute_batch("commit").unwrap();
            }));
        });
        connection
            .busy_handler(Some(|_| {
                BEFORE_LOCK
                    .with(|slot| slot.borrow_mut().take())
                    .map(|change| change())
                    .is_some()
            }))
            .unwrap();
        refresh_file(
            &mut connection,
            spelling.stored_root(),
            &path,
            row_locations,
            &CancellationToken::new(),
            &mut Refresh::default(),
        )
        .unwrap();

        BEFORE_LOCK.with(|slot| assert!(slot.borrow().is_none(), "it never waited for the lock"));
        let due: bool = connection
            .query_row("select exists(select 1 from pending)", [], |row| row.get(0))
            .unwrap();
        (seen, due, matching(&connection, "firstneedle"))
    });

    assert_eq!(
        outcomes,
        [
            ("unchanged", true, 1),
            ("new", true, 0),
            ("missing", true, 1)
        ]
    );
}

// Covers: a search must not wait without end for another one's refresh, which
// a transcript on a hung mount can hold, and must see a cancel meanwhile.
// Owner: search index refresh.
#[test]
fn waiting_for_a_turn_ends() {
    let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let cancelled = CancellationToken::new();
    cancelled.cancel();

    let mut patience = Duration::ZERO;
    let gave_up = take_turn(&mut patience, &CancellationToken::new()).unwrap_err();
    let stopped = take_turn(&mut patience, &cancelled).unwrap_err();

    let busy = |error: &anyhow::Error| crate::sqlite_support::is_lock_contention(error.as_ref());
    assert_eq!((busy(&gave_up), busy(&stopped)), (true, false));
}
