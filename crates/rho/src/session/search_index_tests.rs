use std::{
    cell::RefCell,
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

use pretty_assertions::assert_eq;
use rho_protocol::MessageId;
use rho_providers::model::Message;
use tempfile::TempDir;

use super::*;
use crate::{
    app::row_locations,
    session::{
        search_dates::{Date, Period},
        search_scope::Reader,
        Session,
    },
};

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

/// The schema of version 7, as Rho 3.34.0 creates it.
const VERSION_7: &str = "create table files (
             key text primary key, path text not null, id text not null,
             cwd text not null, worktree text not null, repo text not null,
             size integer not null, stamp text not null, omitted integer not null,
             person_facing integer not null);
         create index files_repo on files(repo);
         create unique index files_path on files(path);
         create index files_worktree on files(worktree);
         create table cursor (identity text not null, seq integer not null);
         create table pending (path text primary key, attempts integer not null);
         create table evidence (
             rowid integer primary key, session text not null references files(key) on delete cascade,
             anchor text not null, role text not null, text text not null,
             omitted integer not null, at_kind text, at_id text, saved_at integer,
             unique(session, anchor));
         create index evidence_session_order on evidence(session,rowid);
         create virtual table evidence_fts using fts5(
             text, content='evidence', content_rowid='rowid', tokenize='porter unicode61');
         create trigger evidence_insert after insert on evidence begin
             insert into evidence_fts(rowid,text) values(new.rowid,new.text);
         end;
         create trigger evidence_delete after delete on evidence begin
             insert into evidence_fts(evidence_fts,rowid,text) values('delete',old.rowid,old.text);
         end;
         pragma user_version=7;";

/// Leaves `root`'s sessions indexed as Rho 3.34.0 does, which knows no bot.
fn index_as_version_7(root: &Path) {
    refreshed(&mut open(root).unwrap(), root, row_locations).unwrap();
    let (index, built) = (root.join("search.sqlite3"), root.join("built.sqlite3"));
    fs::rename(&index, &built).unwrap();
    let connection = Connection::open(&index).unwrap();
    connection.execute_batch(VERSION_7).unwrap();
    connection
        .execute("attach ?1 as built", [built.to_str().unwrap()])
        .unwrap();
    connection
        .execute_batch(
            "insert into files select key,path,id,cwd,worktree,repo,size,stamp,omitted,1
                 from built.files;
             insert into evidence select * from built.evidence;
             insert into cursor select * from built.cursor;",
        )
        .unwrap();
}

/// Everything `connection`'s index is made of: the columns of `files`, which
/// a table altered later spells otherwise, and the SQL of all else.
fn schema(connection: &Connection) -> Vec<String> {
    connection
        .prepare(
            "select 'files.'||name||' '||type||' '||\"notnull\"||' '||pk
                 from pragma_table_info('files')
             union all select * from (
                 select sql from sqlite_schema where sql is not null and name<>'files'
                 order by name)",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

// Covers: an upgrade from version 7 that reads every transcript again, or
// leaves another index than a new one, such as without what a refresh adds.
// Owner: search index SQLite migration.
#[test]
fn version_7_is_upgraded_without_reading_transcripts() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    session.append_message(&Message::user_text("kept")).unwrap();
    index_as_version_7(root.path());

    let mut connection = open(root.path()).unwrap();
    let before = matching(&connection, "kept");
    let refresh = refreshed(&mut connection, root.path(), row_locations).unwrap();

    assert_eq!((before, matching(&connection, "kept")), (1, 1));
    assert_eq!((refresh.reconciled, refresh.bytes_read), (false, 0));
    let new = TempDir::new().unwrap();
    let mut new_index = open(new.path()).unwrap();
    refreshed(&mut new_index, new.path(), row_locations).unwrap();
    assert_eq!(schema(&connection), schema(&new_index));
}

// Covers: an upgrade that stops halfway leaves an index of neither version,
// which no later open can upgrade. Owner: search index SQLite migration.
#[test]
fn an_upgrade_that_stops_halfway_leaves_version_7() {
    let root = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let cwd = home.path().join(rho_bot::paths::BOT);
    fs::create_dir(&cwd).unwrap();
    let session = Session::create_in_root(root.path(), &cwd).unwrap();
    session.append_message(&Message::user_text("kept")).unwrap();
    index_as_version_7(root.path());
    let state = |connection: &Connection| {
        let version: u32 = connection
            .query_row("pragma user_version", [], |row| row.get(0))
            .unwrap();
        (version, schema(connection), matching(connection, "kept"))
    };
    let mut connection = Connection::open(root.path().join("search.sqlite3")).unwrap();
    let whole = state(&connection);
    connection
        .execute_batch(
            "create temp trigger stop before insert on main.pending begin
                 select raise(abort, 'stopped');
             end;",
        )
        .unwrap();

    migrate(&mut connection).unwrap_err();
    assert_eq!(state(&connection), whole);
    drop(connection);

    let upgraded = state(&open(root.path()).unwrap());
    assert_eq!((upgraded.0, upgraded.2), (SCHEMA_VERSION, 1));
}

// Covers: what others wrote in a bot's channel found by any session once an
// index that held it as a person's is upgraded. Owner: search index SQLite
// migration.
#[test]
fn an_upgrade_shows_a_bots_channel_to_its_chat_alone() {
    let home = TempDir::new().unwrap();
    let root = home.path().join("sessions");
    let channel = home.path().join(rho_bot::paths::BOT).join("100");
    let project = TempDir::new().unwrap();
    fs::create_dir_all(&channel).unwrap();
    fs::create_dir_all(&root).unwrap();
    let [in_channel, in_project] = [channel.as_path(), project.path()].map(|cwd| {
        let session = Session::create_in_root(&root, cwd).unwrap();
        session
            .append_message(&Message::user_text("botneedle"))
            .unwrap();
        session.id().to_owned()
    });
    index_as_version_7(&root);
    let found = |connection: &Connection, reader: Reader| {
        connection
            .prepare(&format!(
                "select f.id from evidence_fts join evidence e on e.rowid=evidence_fts.rowid
                 join files f on f.key=e.session
                 where evidence_fts match 'botneedle' and {}",
                reader.finds()
            ))
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<BTreeSet<String>>>()
            .unwrap()
    };
    let persons = BTreeSet::from([in_project.clone()]);

    let mut connection = open(&root).unwrap();
    assert_eq!(found(&connection, Reader::Session), persons);
    assert!(!complete(&connection).unwrap());
    log_writes(&connection);
    let refresh = refreshed(&mut connection, &root, row_locations).unwrap();

    assert_eq!(found(&connection, Reader::Session), persons);
    assert_eq!(
        found(&connection, Reader::BotChat(BotRoot::Legacy)),
        BTreeSet::from([in_channel, in_project])
    );
    // It alone is read again, and what it holds isn't written again.
    assert_eq!(refresh.files_updated, 1);
    assert_eq!(writes(&connection), strings(&[]));
    assert!(complete(&connection).unwrap());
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

// Covers: an update must keep the rows whose anchors match, those after one that
// is gone too, and no other, and rowids must stay in transcript order, which a
// read's next and previous anchors follow. Owner: search index evidence rows.
#[test]
fn an_update_keeps_the_evidence_that_stays_in_order() {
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
    let cases = [
        ("unchanged", before.to_vec(), &[][..]),
        ("shorter", before[..2].to_vec(), &["-c"][..]),
        ("one gone", vec![row("a"), row("c")], &["-b"][..]),
        (
            "inserted",
            vec![row("a"), row("x"), row("b"), row("c")],
            &["-b", "-c", "+x", "+b", "+c"][..],
        ),
        (
            "changed",
            vec![row("a"), row("y"), row("c")],
            &["-b", "-c", "+y", "+c"][..],
        ),
    ];
    let mut connection = open(root.path()).unwrap();
    let plan = format!("explain query plan {}", search_evidence::STORED_SQL);
    let step: String = connection
        .query_row(&plan, ["key"], |row| row.get("detail"))
        .unwrap();
    assert!(step.contains("COVERING INDEX"), "it reads the text: {step}");
    log_writes(&connection);
    for (name, after, expected) in cases {
        let transaction = begin(&mut connection).unwrap();
        transaction
            .execute(
                "insert into files values('key','','','','','',0,'',0,1,null)",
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
// must not lose evidence. A newer read another refresh finished stands. A
// transcript that changed under the read has what was read, or one a session
// saves to all the time is never found, and is read again. A transcript another refresh left to have its scope
// resolved stays due for that. Refreshes in this process wait their turn
// instead, or each search at once would hold its own parsed copy in memory.
// Owner: search index refresh.
#[test]
fn others_write_while_a_transcript_is_read() {
    enum Meanwhile {
        TakesTheLock,
        SavesAndRefreshes,
        SavesAndRefreshesWithoutScope,
        Saves,
    }
    let cases = [
        (Meanwhile::TakesTheLock, (None, [1, 1, 0])),
        (Meanwhile::SavesAndRefreshes, (None, [1, 1, 1])),
        (
            Meanwhile::SavesAndRefreshesWithoutScope,
            (Some(MAX_COUNTED_ATTEMPTS), [1, 1, 1]),
        ),
        (Meanwhile::Saves, (Some(MAX_COUNTED_ATTEMPTS), [1, 1, 0])),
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
        // It waits for its scope alone, which is no failed read to count on from.
        connection
            .execute(
                "insert into pending select path,?1 from files",
                [MAX_COUNTED_ATTEMPTS],
            )
            .unwrap();

        let (done, ran) = mpsc::channel();
        let (path, other) = (root.path().to_owned(), session.clone());
        MEANWHILE.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                let turns = turns_of(RootSpelling::of(&path).stored_root());
                assert!(turns.try_lock().is_err(), "others here could read it too");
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
                    Meanwhile::SavesAndRefreshes | Meanwhile::SavesAndRefreshesWithoutScope => {
                        save();
                        // As another process does: this one's wait their turn.
                        let spelling = RootSpelling::of(&path);
                        refresh_file(
                            &mut peer,
                            spelling.stored_root(),
                            &spelling.to_stored(other.path()),
                            row_locations,
                            &mut Refresh::default(),
                        )
                        .unwrap();
                        if matches!(meanwhile, Meanwhile::SavesAndRefreshesWithoutScope) {
                            peer.execute(
                                "insert into pending select path,?1 from files",
                                [MAX_COUNTED_ATTEMPTS],
                            )
                            .unwrap();
                        }
                    }
                    Meanwhile::Saves => save(),
                }
                done.send(()).unwrap();
            }));
        });
        refreshed(&mut connection, root.path(), locate_meanwhile).unwrap();
        ran.try_recv().expect("the refresh read no transcript");

        let attempts: Option<u32> = connection
            .query_row("select max(attempts) from pending", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            (
                attempts,
                ["firstneedle", "secondneedle", "thirdneedle"]
                    .map(|word| matching(&connection, word))
            ),
            expected
        );
    }
}

/// The ways a transcript changes.
#[derive(Clone, Copy, Debug)]
enum Change {
    Says,
    Compacts,
    Moves,
    /// Rewrites the last records in place.
    SetsMetadata,
    /// Leaves half a record, as a crash does.
    Tears,
    /// Takes the last record back, as a save that failed does.
    TakesBack,
}

impl Change {
    fn make(self, session: &Session) {
        match self {
            Self::Says => session.append_message(&Message::user_text("said")).unwrap(),
            Self::Compacts => session
                .replace_history(&[Message::user_text("summary")])
                .unwrap(),
            Self::Moves => {
                let tree = session.session_tree().unwrap();
                let first = tree.nodes_in_storage_order().next().unwrap().id();
                session.set_leaf(first).unwrap();
            }
            Self::SetsMetadata => {
                let saved = session.replace_session_metadata(&[("key", "value")]);
                assert!(saved.unwrap());
            }
            Self::Tears => {
                let mut file = File::options().append(true).open(session.path()).unwrap();
                std::io::Write::write_all(&mut file, br#"{"type":"node","id":"#).unwrap();
            }
            Self::TakesBack => {
                let saved = fs::read(session.path()).unwrap();
                let (_, before) = saved.split_last().unwrap();
                let end = before.iter().rposition(|&byte| byte == b'\n').unwrap() + 1;
                let file = File::options().write(true).open(session.path()).unwrap();
                file.set_len(end as u64).unwrap();
            }
        }
    }
}

// Covers: a message missing from the index for good, or one in it that the file
// doesn't hold, after a change under a read that was written all the same, or as
// the tree an open session keeps took the place of its file.
// Owner: search index refresh.
#[test]
fn an_open_session_is_indexed_as_its_file_is() {
    use Change::*;
    for change in [Says, Compacts, Moves, SetsMetadata, Tears, TakesBack] {
        let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
        Says.make(&session);
        let mut kept = open(root.path()).unwrap();
        for during_a_read in [true, false] {
            Says.make(&session);
            if during_a_read {
                let session = session.clone();
                let make = Box::new(move || change.make(&session));
                MEANWHILE.with(|slot| *slot.borrow_mut() = Some(make));
                refreshed(&mut kept, root.path(), locate_meanwhile).unwrap();
                MEANWHILE.with(|slot| assert!(slot.borrow().is_none(), "it read nothing"));
            } else {
                change.make(&session);
            }
            refreshed(&mut kept, root.path(), row_locations).unwrap();

            // Not open there, so read from the file.
            let copied = TempDir::new().unwrap();
            let copy = copied
                .path()
                .join(session.path().strip_prefix(root.path()).unwrap());
            fs::create_dir_all(copy.parent().unwrap()).unwrap();
            fs::copy(session.path(), copy).unwrap();
            let mut fresh = open(copied.path()).unwrap();
            refreshed(&mut fresh, copied.path(), row_locations).unwrap();
            assert_eq!(
                stored_rows(&kept),
                stored_rows(&fresh),
                "{change:?}, during a read: {during_a_read}"
            );
        }
        crate::session::tree_reader::with_tree_at(session.path(), |_| {
            let is_the_sessions = session.write_lock.try_lock().is_err();
            assert!(is_the_sessions, "read from the file, though it is open");
            Ok(())
        })
        .unwrap();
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
             insert into files select i,i,i,'','','',0,'',0,1,null from n",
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

// Covers: a search of the current session alone must not read a row for each
// match in all other sessions, of which a large store has many.
// Owner: search index SQLite schema.
#[test]
fn a_search_of_one_session_reads_no_others_messages() {
    let root = TempDir::new().unwrap();
    let connection = open(root.path()).unwrap();
    let period = Period::new(Some(Date::Second(0)), None, &chrono::Utc).unwrap();

    for period in [None, period] {
        let matches = crate::session::search::current_matches(period);
        let plan: Vec<String> = connection
            .prepare(&format!(
                "explain query plan {matches} select * from matches"
            ))
            .unwrap()
            .query_map(["word", "session", "chat"], |row| row.get("detail"))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let reads: Vec<_> = plan
            .iter()
            .filter(|step| step.starts_with("SEARCH e ") || step.starts_with("SCAN e "))
            .collect();
        assert!(
            !reads.is_empty() && reads.iter().all(|step| step.ends_with("(session=?)")),
            "{plan:?}"
        );
    }
}

thread_local! {
    /// What a refresh's wait for the write lock runs, once.
    static BEFORE_LOCK: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// Has another process hold the write lock until `connection` waits for it,
/// then make `change` and let go.
fn change_before_lock(
    connection: &mut Connection,
    root: &Path,
    change: impl FnOnce(&Connection) + 'static,
) {
    let peer = open(root).unwrap();
    peer.execute_batch("begin immediate").unwrap();
    BEFORE_LOCK.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            change(&peer);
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

        // The transcript grows, and the other process fails to read it.
        let changed = path.clone();
        change_before_lock(&mut connection, root.path(), move |peer| {
            fs::write(&changed, grown).unwrap();
            peer.execute(
                "insert into pending values(?1,1)",
                [changed.to_string_lossy()],
            )
            .unwrap();
        });
        refresh_file(
            &mut connection,
            spelling.stored_root(),
            &path,
            row_locations,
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
            ("new", true, 1),
            ("missing", true, 1)
        ]
    );
}

// Covers: a session's folder must be looked at before the write lock is
// taken, as its disk may take seconds, and one whose disk didn't answer stays
// due for another look without counting as missing, whether its transcript was
// written or unchanged. Owner: search index refresh.
#[cfg(unix)]
#[test]
fn a_folder_is_looked_at_before_the_lock() {
    let root = TempDir::new().unwrap();
    let disk = TempDir::new().unwrap();
    let folder = disk.path().canonicalize().unwrap().join("project");
    // A link to itself fails every look, but not as something missing does.
    std::os::unix::fs::symlink(&folder, &folder).unwrap();
    let session = Session::create_in_root(root.path(), &folder).unwrap();
    session
        .append_message(&Message::user_text("firstneedle"))
        .unwrap();
    let mut connection = open(root.path()).unwrap();
    let due = |connection: &mut Connection| {
        refreshed(connection, root.path(), row_locations).unwrap();
        let due: i64 = connection
            .query_row("select count(*) from pending", [], |row| row.get(0))
            .unwrap();
        (due, complete(connection).unwrap())
    };

    let written = due(&mut connection);
    change_before_lock(&mut connection, root.path(), move |_| {
        fs::remove_file(&folder).unwrap();
        fs::create_dir(&folder).unwrap();
    });
    let unchanged = due(&mut connection);
    BEFORE_LOCK.with(|slot| assert!(slot.borrow().is_none(), "it never waited for the lock"));

    assert_eq!(
        (written, unchanged, due(&mut connection)),
        ((1, true), (1, true), (0, true))
    );
}

// Covers: a search must not wait without end for another one's refresh, which
// a transcript on a hung mount can hold, and must see a cancel meanwhile.
// Owner: search index refresh.
#[test]
fn waiting_for_a_turn_ends() {
    let turns = Mutex::default();
    let _turn = turns.lock().unwrap();
    let cancelled = CancellationToken::new();
    cancelled.cancel();

    let gave_up = take_turn(&turns, Duration::ZERO, &CancellationToken::new()).unwrap_err();
    let stopped = take_turn(&turns, Duration::MAX, &cancelled).unwrap_err();

    let busy = |error: &anyhow::Error| crate::sqlite_support::is_lock_contention(error.as_ref());
    assert_eq!((busy(&gave_up), busy(&stopped)), (true, true));
}

// Covers: a refresh must not wait for one of another index, whose files it
// doesn't read. Owner: search index refresh.
#[test]
fn a_refresh_does_not_wait_for_another_index() {
    let (busy, root) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let turns = turns_of(RootSpelling::of(busy.path()).stored_root());
    let _turn = turns.lock().unwrap();
    let mut connection = open(root.path()).unwrap();

    refreshed(&mut connection, root.path(), row_locations).unwrap();
}

// Covers: each of many searches at once running a refresh of its own, in turn,
// though one that began after they asked holds all they wait for; or that one
// standing in for a reconcile, which looks at more.
// Owner: search index refresh.
#[test]
fn a_refresh_covers_all_who_asked_before_it_began() {
    let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let mut connection = open(root.path()).unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    session.append_message(&Message::user_text("late")).unwrap();
    let turns = turns_of(RootSpelling::of(root.path()).stored_root());
    let mut checked = |reconcile| {
        let live = CancellationToken::new();
        refresh(
            &mut connection,
            root.path(),
            reconcile,
            row_locations,
            &live,
        )
        .unwrap()
        .files_checked
    };

    let later = Instant::now() + Duration::from_secs(3600);
    turns.lock().unwrap().ended(later, /*reconcile*/ false);
    assert_eq!([checked(false), checked(true)], [0, 1]);
    session
        .append_message(&Message::user_text("later"))
        .unwrap();
    assert_eq!(checked(false), 1, "it asked after the last one began");
    turns.lock().unwrap().ended(later, /*reconcile*/ true);
    assert_eq!([checked(false), checked(true)], [0, 0]);
}

thread_local! {
    /// What [`before_file`] runs, for each file of a refresh on this thread.
    static BEFORE_FILE: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
}

/// Runs as a refresh turns to its next file.
pub(super) fn before_file() {
    BEFORE_FILE.with(|before| {
        if let Some(before) = before.borrow_mut().as_mut() {
            before();
        }
    });
}

// Covers: newer searches must not take the turn from a refresh between its
// files, or it runs out of patience and the cursor never moves; one that
// waited for it must not check the same files again. Owner: search index
// refresh.
#[test]
fn a_refresh_keeps_its_turn_until_it_is_done() {
    let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let mut connection = open(root.path()).unwrap();
    // Nobody waits for the first one.
    refreshed(&mut connection, root.path(), row_locations).unwrap();
    for text in ["firstneedle", "secondneedle"] {
        let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
        session.append_message(&Message::user_text(text)).unwrap();
    }
    let turns = turns_of(RootSpelling::of(root.path()).stored_root());
    let (path, got_in) = (root.path().to_owned(), Arc::new(Mutex::new(Vec::new())));
    let (entries, (started, newcomer)) = (Arc::clone(&got_in), mpsc::channel());
    let mut started = Some(started);
    BEFORE_FILE.with(|before| {
        *before.borrow_mut() = Some(Box::new(move || {
            let turn = take_turn(&turns, Duration::ZERO, &CancellationToken::new());
            entries.lock().unwrap().push(turn.is_ok());
            drop(turn);
            let Some(started) = started.take() else {
                return;
            };
            let (path, users) = (path.clone(), Arc::strong_count(&turns));
            let waiting = std::thread::spawn(move || {
                let mut connection = open(&path).unwrap();
                refreshed(&mut connection, &path, row_locations).unwrap()
            });
            // It has the lock at hand, so it waits for it from here on.
            while Arc::strong_count(&turns) == users {
                assert!(!waiting.is_finished(), "the newcomer never waited");
                std::thread::yield_now();
            }
            started.send(waiting).unwrap();
        }));
    });

    let first = refreshed(&mut connection, root.path(), row_locations).unwrap();
    BEFORE_FILE.with(|before| before.borrow_mut().take());
    let second = newcomer.recv().unwrap().join().unwrap();

    assert_eq!(*got_in.lock().unwrap(), [false, false]);
    assert_eq!((first.files_checked, second.files_checked), (2, 0));
}

// Covers: a session an older Rho indexed with a checklist restatement as a
// person's message still found by it after an upgrade, or every other
// transcript read again to get rid of it. Owner: search index SQLite migration.
#[test]
fn an_upgrade_forgets_checklist_restatements() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let [holding, _other] = ["held", "other"].map(|text| {
        let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
        session.append_message(&Message::user_text(text)).unwrap();
        session
    });
    let mut connection = open(root.path()).unwrap();
    refreshed(&mut connection, root.path(), row_locations).unwrap();
    let Message::User(blocks) = crate::tools::todo::restated_for_tests("noteneedle") else {
        panic!("a restatement is a user message");
    };
    let text = blocks
        .iter()
        .filter_map(|block| match block {
            rho_providers::model::ContentBlock::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    connection
        .execute(
            "insert into evidence(session,anchor,role,text,omitted)
             select key,'restated','user',?1,0 from files where id=?2",
            params![text, holding.id()],
        )
        .unwrap();
    connection.pragma_update(None, "user_version", 9).unwrap();
    drop(connection);

    let mut connection = open(root.path()).unwrap();
    assert_eq!(matching(&connection, "noteneedle"), 1);
    let refresh = refreshed(&mut connection, root.path(), row_locations).unwrap();

    assert_eq!(
        (
            matching(&connection, "noteneedle"),
            matching(&connection, "held"),
            refresh.files_updated
        ),
        (0, 1, 1)
    );
}

// Covers: a log that a long refresh left large must not slow every later one.
// Owner: search index storage
#[test]
fn a_large_log_is_cut_once_it_is_in_the_index() {
    let root = TempDir::new().unwrap();
    let connection = open(root.path()).unwrap();
    let log = root.path().join("search.sqlite3-wal");
    connection
        .execute_batch(&format!(
            "pragma wal_autocheckpoint=0;
             create table filler(bytes);
             insert into filler values(zeroblob({LOG_LIMIT}));"
        ))
        .unwrap();
    assert!(fs::metadata(&log).unwrap().len() > LOG_LIMIT);

    connection
        .execute_batch("pragma wal_checkpoint(restart); insert into filler values(1);")
        .unwrap();
    assert_eq!(fs::metadata(&log).unwrap().len(), LOG_LIMIT);
}
