use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use rho_providers::model::Message;
use rusqlite::{params, Connection};
use tempfile::TempDir;

use super::super::file_record::AFTER_READ;
use super::super::persistence::{
    session_dir_in_root, session_file_stats, workspace_key, SessionStore,
};
use super::super::{
    SessionIndexRecord, SessionOrigin, SessionProvenance, SessionSummary, SessionTarget,
};
use super::{
    child_summaries,
    list::{one_row_per_file, read_unsorted, SQL_SORTS},
    list_all_sessions, list_workspace_sessions, matching_session_paths,
    matching_sessions_any_workspace, migrate_index, open_index, open_spelled,
    reconcile::{
        apply_reconciliation_updates, fill, is_filled, reconcile_sessions_with_hook, ReconcileScope,
    },
    summaries_matching_id_prefix, sync_workspace, RootSpelling, BEFORE_FILE_CHECK,
};

#[test]
fn cold_workspace_sync_indexes_all_transcripts() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    write_test_session(root.path(), cwd.path(), "cold-a", 10, "first cold");
    write_test_session(root.path(), cwd.path(), "cold-b", 20, "second cold");

    sync_workspace(root.path(), cwd.path()).unwrap();

    let summaries = list_workspace_sessions(root.path(), cwd.path()).unwrap();
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0].id, "cold-b");
    assert_eq!(
        summaries[0].first_user_message.as_deref(),
        Some("second cold")
    );
    assert_eq!(summaries[1].id, "cold-a");
    assert_eq!(
        summaries[1].first_user_message.as_deref(),
        Some("first cold")
    );
}

#[test]
fn stale_workspace_sync_refreshes_changed_and_drops_missing() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let keep_path = write_test_session(root.path(), cwd.path(), "keep", 30, "keep me");
    let drop_path = write_test_session(root.path(), cwd.path(), "drop", 40, "drop me");
    sync_workspace(root.path(), cwd.path()).unwrap();

    // Rewrite keep so size/mtime force a stale re-summarize.
    fs::write(
        &keep_path,
        session_transcript_contents(cwd.path(), "keep", 30, "kept after edit"),
    )
    .unwrap();
    fs::remove_file(&drop_path).unwrap();

    sync_workspace(root.path(), cwd.path()).unwrap();
    let summaries = list_workspace_sessions(root.path(), cwd.path()).unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].id, "keep");
    assert_eq!(
        summaries[0].first_user_message.as_deref(),
        Some("kept after edit")
    );
}

// Covers: a transcript stored under one workspace cannot publish another
// workspace from its header into that workspace's index rows.
// Owner: session index reconciliation
#[test]
fn workspace_sync_rejects_misplaced_transcript() {
    let root = TempDir::new().unwrap();
    let owner = TempDir::new().unwrap();
    let foreign = TempDir::new().unwrap();
    let path = write_test_session(root.path(), owner.path(), "misplaced", 10, "prompt");
    fs::write(
        path,
        session_transcript_contents(foreign.path(), "misplaced", 10, "prompt"),
    )
    .unwrap();

    sync_workspace(root.path(), owner.path()).unwrap();

    assert_eq!(
        list_workspace_sessions(root.path(), owner.path()).unwrap(),
        []
    );
    assert_eq!(list_all_sessions(root.path()).unwrap(), []);
}

// Covers: a current-looking index row with a cwd that disagrees with its
// workspace key must be repaired from the owning transcript.
// Owner: session index reconciliation
#[test]
fn workspace_sync_repairs_mismatched_index_cwd() {
    let root = TempDir::new().unwrap();
    let owner = TempDir::new().unwrap();
    let foreign = TempDir::new().unwrap();
    write_test_session(root.path(), owner.path(), "mismatched", 10, "prompt");
    sync_workspace(root.path(), owner.path()).unwrap();

    {
        let connection = open_index(root.path()).unwrap();
        let connection = connection.lock().unwrap();
        connection
            .execute(
                "update sessions set cwd = ?1 where workspace_key = ?2 and id = ?3",
                params![
                    foreign.path().to_string_lossy().as_ref(),
                    workspace_key(owner.path()),
                    "mismatched"
                ],
            )
            .unwrap();
    }

    sync_workspace(root.path(), owner.path()).unwrap();

    let summaries = list_workspace_sessions(root.path(), owner.path()).unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].cwd, owner.path());
}

// Covers: a list must not open a transcript whose size and time match its row,
// as opening every one made it slow with the size of the store; once either
// differs, one that now names another workspace must lose its row. Rho writes a
// session's workspace once, so only another program can change it and keep both.
// Owner: session index reconciliation
#[test]
fn a_warm_sync_opens_only_transcripts_whose_stats_changed() {
    let root = TempDir::new().unwrap();
    let owner = TempDir::new().unwrap();
    let foreign = TempDir::new().unwrap();
    let path = write_test_session(root.path(), owner.path(), "warm-owner", 10, "prompt");
    sync_workspace(root.path(), owner.path()).unwrap();

    let original = fs::read(&path).unwrap();
    let replacement =
        session_transcript_contents(foreign.path(), "warm-owner", 10, "prompt").into_bytes();
    assert_eq!(replacement.len(), original.len());
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let original_stats = session_file_stats(&path);
    fs::write(&path, replacement).unwrap();
    let set_modified = |modified| {
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(modified))
            .unwrap();
    };
    let rows = || -> i64 {
        open_index(root.path())
            .unwrap()
            .lock()
            .unwrap()
            .query_row(
                "select count(*) from sessions where workspace_key = ?1 and id = ?2",
                params![workspace_key(owner.path()), "warm-owner"],
                |row| row.get(0),
            )
            .unwrap()
    };
    set_modified(modified);
    assert_eq!(session_file_stats(&path), original_stats);
    sync_workspace(root.path(), owner.path()).unwrap();
    let unchanged = rows();

    set_modified(modified + std::time::Duration::from_secs(1));
    sync_workspace(root.path(), owner.path()).unwrap();

    assert_eq!((unchanged, rows()), (1, 0));
}

// Covers: a save holds the index's one write connection while its commit
// waits for the disk; a list with nothing to write must answer meanwhile.
// Owner: session index list
#[test]
fn an_unchanged_list_does_not_wait_for_a_save() {
    const TRIPWIRE: std::time::Duration = std::time::Duration::from_secs(60);
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    write_test_session(root.path(), cwd.path(), "saved", 10, "prompt");
    let listed = list_all_sessions(root.path()).unwrap();
    let index = open_index(root.path()).unwrap();
    let saving = index.lock().unwrap();

    let (answer, answered) = std::sync::mpsc::channel();
    let (list_root, list_cwd) = (root.path().to_owned(), cwd.path().to_owned());
    std::thread::spawn(move || {
        answer.send(list_all_sessions(&list_root).unwrap()).unwrap();
        answer
            .send(list_workspace_sessions(&list_root, &list_cwd).unwrap())
            .unwrap();
    });
    let lists = [(); 2].map(|()| answered.recv_timeout(TRIPWIRE));

    drop(saving);
    assert_eq!(lists, [Ok(listed.clone()), Ok(listed)]);
}

// Covers: rows carry whole messages, so a list that sorts them in SQL writes
// temporary files and holds the connection meanwhile. The order, and the row
// kept of a file that has several, must stay what callers were given.
// Owner: session index list
#[test]
fn a_list_orders_its_rows_without_sorting_them_in_sql() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    for id in ["b", "a", "older", "newest"] {
        write_test_session(root.path(), cwd.path(), id, 10, "prompt");
    }
    list_all_sessions(root.path()).unwrap();
    open_index(root.path())
        .unwrap()
        .lock()
        .unwrap()
        .execute_batch(
            "update sessions set updated_at = 20, created_at = 5;
             update sessions set updated_at = 30, created_at = 1 where id = 'newest';
             update sessions set created_at = 4 where id = 'older';",
        )
        .unwrap();
    SQL_SORTS.take();

    let ids = |listed: Vec<SessionSummary>| -> Vec<String> {
        listed.into_iter().map(|session| session.id).collect()
    };
    let everywhere = ids(list_all_sessions(root.path()).unwrap());
    let here = ids(list_workspace_sessions(root.path(), cwd.path()).unwrap());

    assert_eq!(everywhere, ["newest", "a", "b", "older"]);
    assert_eq!(here, everywhere);
    assert_eq!(SQL_SORTS.take(), [0, 0]);
}

// Covers: rows sorted here must come out as SQL sorted them, which compares
// text: `/a-b` before `/a/b`, and `/p//a` apart from the `/p/a` next to it.
// Owner: session index list
#[test]
fn rows_sorted_here_come_out_as_sql_sorted_them() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate_index(&mut connection).unwrap();
    for (workspace, id, path, cwd, updated_at, created_at) in [
        ("k1", "one", "/p/one", "/a/b", 5, 1),
        ("k2", "one", "/p/one", "/a-b", 5, 1),
        ("k3", "one", "/p//a", "/y", 5, 1),
        ("k4", "two", "/p/two", "/a", 3, 9),
        ("k5", "two", "/p/two", "/z", 9, 1),
        ("k6", "tie", "/p/a", "/c/d", 5, 1),
        ("k7", "tie", "/p/b", "/c-d", 5, 1),
        ("k8", "later", "/p/later", "/a", 5, 2),
        ("k9", "a", "/p/last", "/a", 1, 1),
    ] {
        connection
            .execute(
                "insert into sessions (workspace_key, id, path, cwd, updated_at, created_at,
                    message_count) values (?1, ?2, ?3, ?4, ?5, ?6, 1)",
                params![workspace, id, path, cwd, updated_at, created_at],
            )
            .unwrap();
    }
    let in_sql: Vec<(String, String, String)> = connection
        .prepare(
            "select id, path, cwd
             from (
                 select *, row_number() over (
                     partition by path order by updated_at desc, cwd asc
                 ) as rn
                 from sessions
             )
             where rn = 1
             order by updated_at desc, created_at desc, id asc, cwd asc",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();

    let spelling = RootSpelling::of(Path::new("/p"));
    let rows = one_row_per_file(read_unsorted(&connection, &spelling, "", []).unwrap());

    let text = |path: PathBuf| path.into_os_string().into_string().unwrap();
    let here: Vec<_> = rows
        .into_iter()
        .map(|row| (row.id, text(row.path), text(row.cwd)))
        .collect();
    assert_eq!(here, in_sql);
}

// Covers: a list or lookup checks each file it found, which can wait for the
// disk; it must hold neither connection meanwhile, or every other list and
// save waits with it.
// Owner: session index list
#[test]
fn no_file_check_holds_an_index_connection() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    write_test_session(root.path(), cwd.path(), "saved", 10, "prompt");
    list_all_sessions(root.path()).unwrap();
    let index = open_spelled(root.path()).unwrap();
    let free = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = std::rc::Rc::clone(&free);
    BEFORE_FILE_CHECK.set(Some(Box::new(move || {
        let is_free = |connection: &std::sync::Mutex<Connection>| connection.try_lock().is_ok();
        seen.borrow_mut()
            .push((is_free(&index.reader), is_free(&index.db)));
    })));

    list_all_sessions(root.path()).unwrap();
    let parent = SessionTarget::new("saved", cwd.path().to_owned());
    child_summaries(root.path(), &parent).unwrap();
    summaries_matching_id_prefix(root.path(), "saved").unwrap();
    matching_session_paths(root.path(), cwd.path(), "saved").unwrap();
    matching_sessions_any_workspace(root.path(), "saved").unwrap();

    // A reconcile reads the header of the one to write and of the one whose row
    // is to go, each when it finds it and again before it writes.
    let lists = free.take();
    write_test_session(root.path(), cwd.path(), "new", 20, "prompt");
    let saved = session_dir_in_root(root.path(), cwd.path()).join("10_saved.jsonl");
    fs::write(saved, "no header").unwrap();
    sync_workspace(root.path(), cwd.path()).unwrap();

    BEFORE_FILE_CHECK.set(None);
    assert_eq!(lists, vec![(true, true); 5]);
    assert_eq!(free.take(), vec![(true, true); 4]);
    let left = list_workspace_sessions(root.path(), cwd.path()).unwrap();
    let left: Vec<_> = left.into_iter().map(|row| row.id).collect();
    assert_eq!(left, ["new"]);
}

// Covers: a session deleted after a reconcile read it, and before it writes, must
// not get its row, and with it its text, back.
// Owner: session index reconciliation
#[test]
fn a_session_deleted_during_a_reconcile_gets_no_row() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let path = write_test_session(root.path(), cwd.path(), "deleted", 10, "private");
    reconcile_sessions_with_hook(root.path(), ReconcileScope::All, || {
        Ok(fs::remove_file(&path)?)
    })
    .unwrap();

    let index = open_index(root.path()).unwrap();
    let rows: i64 = index
        .lock()
        .unwrap()
        .query_row("select count(*) from sessions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

// Covers: a transcript and index row recreated between scan and commit must not
// be erased by a stale delete, and a competing malformed upsert is canonicalized.
// Owner: session index reconciliation
#[test]
fn reconciliation_revalidates_competing_index_writes() {
    let stale_root = TempDir::new().unwrap();
    let stale_owner = TempDir::new().unwrap();
    let stale_path = write_test_session(
        stale_root.path(),
        stale_owner.path(),
        "stale-race",
        10,
        "prompt",
    );
    sync_workspace(stale_root.path(), stale_owner.path()).unwrap();
    let stale_transcript = fs::read(&stale_path).unwrap();
    fs::remove_file(&stale_path).unwrap();
    let stale_key = workspace_key(stale_owner.path());
    let stale_scope = ReconcileScope::Workspace {
        workspace_key: stale_key.clone(),
    };
    reconcile_sessions_with_hook(stale_root.path(), stale_scope, || {
        fs::write(&stale_path, stale_transcript)?;
        let competing = Connection::open(stale_root.path().join("index.sqlite3"))?;
        competing.execute(
            "update sessions set title = 'competing title'
             where workspace_key = ?1 and id = ?2",
            params![stale_key, "stale-race"],
        )?;
        Ok(())
    })
    .unwrap();
    let stale_connection = open_index(stale_root.path()).unwrap();
    let stale_connection = stale_connection.lock().unwrap();
    let stale_title: Option<String> = stale_connection
        .query_row(
            "select title from sessions where workspace_key = ?1 and id = ?2",
            params![workspace_key(stale_owner.path()), "stale-race"],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stale_title.as_deref(), Some("competing title"));
    drop(stale_connection);

    let upsert_root = TempDir::new().unwrap();
    let upsert_owner = TempDir::new().unwrap();
    let foreign = TempDir::new().unwrap();
    let upsert_path = write_test_session(
        upsert_root.path(),
        upsert_owner.path(),
        "upsert-race",
        10,
        "prompt",
    );
    let upsert_key = workspace_key(upsert_owner.path());
    let upsert_scope = ReconcileScope::Workspace {
        workspace_key: upsert_key.clone(),
    };
    reconcile_sessions_with_hook(upsert_root.path(), upsert_scope, || {
        let competing = Connection::open(upsert_root.path().join("index.sqlite3"))?;
        competing.execute(
            "insert into sessions (
                workspace_key, cwd, id, path, created_at, updated_at, message_count
             ) values (?1, ?2, ?3, ?4, 1, 1, 0)",
            params![
                upsert_key,
                foreign.path().to_string_lossy().as_ref(),
                "upsert-race",
                upsert_path.to_string_lossy().as_ref()
            ],
        )?;
        Ok(())
    })
    .unwrap();
    let upsert_connection = open_index(upsert_root.path()).unwrap();
    let upsert_connection = upsert_connection.lock().unwrap();
    let stored_cwd: String = upsert_connection
        .query_row(
            "select cwd from sessions where workspace_key = ?1 and id = ?2",
            params![workspace_key(upsert_owner.path()), "upsert-race"],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(Path::new(&stored_cwd), upsert_owner.path());
}

#[test]
fn workspace_updates_apply_atomically() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate_index(&mut connection).unwrap();
    connection
        .execute_batch(
            "create trigger fail_second_insert before insert on sessions
             begin
               select raise(abort, 'forced failure')
               where (select count(*) from sessions) >= 1;
             end;",
        )
        .unwrap();

    let first = test_index_record("atomic-a", "/tmp/a.jsonl", "first");
    let second = test_index_record("atomic-b", "/tmp/b.jsonl", "second");
    let records = vec![
        (("ws".into(), "atomic-a".into()), first),
        (("ws".into(), "atomic-b".into()), second),
    ];
    let error = apply_reconciliation_updates(&mut connection, &records, &[]).unwrap_err();
    assert!(error.to_string().contains("forced failure"));

    let count: i64 = connection
        .query_row("select count(*) from sessions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0, "failed batch must roll back every upsert");
}

#[test]
fn workspace_updates_delete_stale_ids_in_same_transaction() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate_index(&mut connection).unwrap();
    let keep = test_index_record("keep", "/tmp/keep.jsonl", "keep");
    let drop = test_index_record("drop", "/tmp/drop.jsonl", "drop");
    let records = vec![
        (("ws".into(), "keep".into()), keep),
        (("ws".into(), "drop".into()), drop),
    ];
    apply_reconciliation_updates(&mut connection, &records, &[]).unwrap();

    let refreshed = test_index_record("keep", "/tmp/keep.jsonl", "kept fresh");
    apply_reconciliation_updates(
        &mut connection,
        &[(("ws".into(), "keep".into()), refreshed)],
        &[("ws".into(), "drop".into())],
    )
    .unwrap();

    let rows = connection
        .prepare("select id, first_user_message from sessions order by id")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![("keep".into(), Some("kept fresh".into()))],
        "upserts and stale deletes must land together"
    );
}

// Covers: the roots a listing reports must follow the transcript even when
// an older Rho, which writes rows without the `added_dirs` column, refreshed
// the row's stamps: an older update keeps the previous roots, an older insert
// (or a pre-column index) leaves none, and both must re-summarize.
// Owner: session index reconciliation
#[test]
fn listed_roots_survive_older_writers() {
    let root = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let cwd = workspace.path().canonicalize().unwrap();
    let session = crate::session::Session::create_in_root(root.path(), &cwd).unwrap();
    let id = rho_sdk::SessionId::from_string(session.id().to_owned()).unwrap();
    let save_roots = |revision: u64, dirs: &[&str]| {
        let history = vec![Message::user_text("hi")];
        let snapshot = rho_sdk::SessionSnapshot::new(
            id.clone(),
            rho_sdk::Revision::from_u64(revision),
            history.clone(),
            rho_providers::model::ModelIdentity::new("provider", "api", "model"),
            rho_sdk::CompactionState::default(),
        )
        .with_metadata(
            crate::added_dirs::METADATA_KEY,
            serde_json::to_string(dirs).unwrap(),
        );
        session.save_snapshot(&snapshot, &history).unwrap();
    };
    let listed_roots = || {
        list_workspace_sessions(root.path(), &cwd).unwrap()[0]
            .added_dirs
            .clone()
    };
    let connection = open_index(root.path()).unwrap();
    let column = |connection: &Connection| -> Option<String> {
        connection
            .query_row("select added_dirs from sessions", [], |row| row.get(0))
            .unwrap()
    };
    save_roots(1, &["/roots/a"]);
    let before_older_save = column(&connection.lock().unwrap());

    save_roots(2, &["/roots/b"]);
    for (writer, left_behind) in [("older update", before_older_save), ("older insert", None)] {
        connection
            .lock()
            .unwrap()
            .execute("update sessions set added_dirs = ?1", [&left_behind])
            .unwrap();
        assert_eq!(listed_roots(), vec![PathBuf::from("/roots/b")], "{writer}");
    }
}

/// A session `worker` saved under `root` for `cwd`, running as agent
/// `worker`, which session `lead` started through session control.
fn started_worker(root: &Path, cwd: &Path) -> crate::session::Session {
    let provenance = SessionProvenance {
        origin: SessionOrigin::Daemon,
        parent: None,
        started_by: Some("lead".into()),
    };
    crate::session::Session::create_with_id_in_root(
        root,
        cwd,
        "worker",
        Some(&crate::session::SavedAgent::named("worker", "fingerprint")),
        provenance,
    )
    .unwrap()
}

// Covers: a listing reads again a session whose header names its runtime
// when a rho that knew no such header wrote its row at the file's own
// stamp, and reports the runtime the header names.
// Owner: session index reconciliation
#[test]
fn a_listing_reads_the_runtime_an_older_rho_left_out_of_a_row() {
    let home = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let cwd = workspace.path().canonicalize().unwrap();
    let (session, _) = crate::session::Session::create_on_agent_in(
        home.path(),
        &cwd,
        "lead",
        crate::session::SavedAgent::named("lead", "fingerprint"),
        rho_other_agents::agent_runtime::AgentRuntime::ClaudeCli,
        SessionOrigin::Daemon.into(),
        rho_protocol::PermissionMode::Bypass,
    )
    .unwrap();
    let root = &session.session_root;
    let runs_on = || list_workspace_sessions(root, &cwd).unwrap()[0].runs_on;
    let created = runs_on();
    let connection = open_index(root).unwrap();
    let column: String = connection
        .lock()
        .unwrap()
        .query_row("select agent_starter from sessions", [], |row| row.get(0))
        .unwrap();
    let mut older: serde_json::Value = serde_json::from_str(&column).unwrap();
    for key in ["handed_off_to", "reads_runtime"] {
        older.as_object_mut().unwrap().remove(key).unwrap();
    }
    connection
        .lock()
        .unwrap()
        .execute(
            "update sessions set agent_starter = ?1",
            [older.to_string()],
        )
        .unwrap();

    let claude = Some(rho_protocol::AgentRuntime::ClaudeCli);
    assert_eq!((created, runs_on()), (claude, claude));
}

// Covers: a session whose row an older Rho gave a checklist restatement as its
// last user message keeps showing it in lists, as its file never changes again;
// or one whose person sent that text is read again at every list.
// Owner: session index reconciliation
#[test]
fn a_listing_reads_a_row_that_ends_in_a_checklist_restatement_once() {
    let Message::User(blocks) = crate::tools::todo::restated_for_tests("task") else {
        panic!("a restatement is a user message");
    };
    let rho_providers::model::ContentBlock::Text(header) = &blocks[0] else {
        panic!("a restatement begins with text");
    };
    let pasted = format!("{header} what is this?");
    for sent in ["prompt", &pasted] {
        let root = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let session = crate::session::Session::create_in_root(root.path(), cwd.path()).unwrap();
        session.append_message(&Message::user_text(sent)).unwrap();
        let index = open_index(root.path()).unwrap();
        let set_last = |older: &str| {
            index
                .lock()
                .unwrap()
                .execute(
                    &format!("update sessions set last_user_message = ?1{older}"),
                    [format!("{header}\n{{}}")],
                )
                .unwrap();
        };
        let listed = || {
            list_workspace_sessions(root.path(), cwd.path()).unwrap()[0]
                .last_user_message
                .clone()
        };

        set_last(", agent_starter = json_remove(agent_starter, '$.knows_restatements')");
        assert_eq!(listed().as_deref(), Some(sent));
        // The row is this build's now, so a list takes what it holds.
        set_last("");
        assert_eq!(listed(), Some(format!("{header}\n{{}}")));
    }
}

/// Each session `list_workspace_sessions` lists: its agent and starter.
fn listed_agents_and_starters(root: &Path, cwd: &Path) -> Vec<(Option<String>, Option<String>)> {
    list_workspace_sessions(root, cwd)
        .unwrap()
        .into_iter()
        .map(|summary| (summary.agent, summary.started_by))
        .collect()
}

// Covers: creating a session writes the agent it runs as and the session
// that started it to its index row, which a listing reports.
// Owner: session index
#[test]
fn creating_a_session_indexes_its_agent_and_starter() {
    let root = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let cwd = workspace.path().canonicalize().unwrap();
    started_worker(root.path(), &cwd);

    assert_eq!(
        listed_agents_and_starters(root.path(), &cwd),
        vec![(Some("worker".to_owned()), Some("lead".to_owned()))]
    );
}

// Covers: the agent and starter a listing reports are the header's, whoever
// wrote the row last: this Rho after an `/agent:` rebind; an older Rho,
// which writes rows without the `agent_starter` column, so its update leaves
// the column at an earlier stamp and its insert leaves it unset; one that
// wrote the column without what a handoff moved the session to, even at the
// file's own stamp; or nobody, once the index is lost and rebuilt from the
// files.
// Owner: session index reconciliation
#[test]
fn listed_agent_and_starter_follow_the_header() {
    let root = TempDir::new().unwrap();
    let workspace = TempDir::new().unwrap();
    let cwd = workspace.path().canonicalize().unwrap();
    let session = started_worker(root.path(), &cwd);
    let connection = open_index(root.path()).unwrap();
    let before_rebind: Option<String> = connection
        .lock()
        .unwrap()
        .query_row("select agent_starter from sessions", [], |row| row.get(0))
        .unwrap();
    let set_column = |value: Option<String>| {
        connection
            .lock()
            .unwrap()
            .execute("update sessions set agent_starter = ?1", [value])
            .unwrap();
    };
    session
        .rewrite_fresh_delegated_identity(
            &crate::session::SavedAgent::named("reviewer", "fingerprint"),
            None,
        )
        .unwrap();

    let mut listings = vec![("rebind", listed_agents_and_starters(root.path(), &cwd))];
    let current: String = connection
        .lock()
        .unwrap()
        .query_row("select agent_starter from sessions", [], |row| row.get(0))
        .unwrap();
    let mut without_handoff: serde_json::Value = serde_json::from_str(&current).unwrap();
    let column = without_handoff.as_object_mut().unwrap();
    column.remove("reads_handoff");
    column.insert("agent".to_owned(), "stale".into());
    set_column(Some(without_handoff.to_string()));
    listings.push((
        "older build at the file's stamp",
        listed_agents_and_starters(root.path(), &cwd),
    ));
    set_column(before_rebind);
    listings.push((
        "older update",
        listed_agents_and_starters(root.path(), &cwd),
    ));
    set_column(None);
    listings.push((
        "older insert",
        listed_agents_and_starters(root.path(), &cwd),
    ));
    connection
        .lock()
        .unwrap()
        .execute("delete from sessions", [])
        .unwrap();
    listings.push(("lost index", listed_agents_and_starters(root.path(), &cwd)));

    let header = vec![(Some("reviewer".to_owned()), Some("lead".to_owned()))];
    assert_eq!(
        listings,
        [
            "rebind",
            "older build at the file's stamp",
            "older update",
            "older insert",
            "lost index",
        ]
        .map(|writer| (writer, header.clone()))
    );
}

// Covers: another Rho process holding the index's write lock must not fail a
// list that finds nothing to write ("database is locked" in rho-ui).
// Owner: session index reconciliation
#[test]
fn an_unchanged_list_does_not_need_the_write_lock() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    write_test_session(root.path(), cwd.path(), "saved", 10, "prompt");
    // Reads as an image-only prompt does: a message, but no text to show.
    write_test_session(root.path(), cwd.path(), "textless", 20, "");
    let listed = list_all_sessions(root.path()).unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|session| (session.message_count, session.first_user_message.as_deref()))
            .collect::<Vec<_>>(),
        [(1, None), (1, Some("prompt"))]
    );

    let other_process = Connection::open(root.path().join("index.sqlite3")).unwrap();
    other_process.execute_batch("begin immediate").unwrap();

    // A process that opens the index now, as each `rho sessions list` does.
    let mut opening = Connection::open(root.path().join("index.sqlite3")).unwrap();
    migrate_index(&mut opening).unwrap();
    assert_eq!(list_all_sessions(root.path()).unwrap(), listed);
    assert_eq!(
        list_workspace_sessions(root.path(), cwd.path()).unwrap(),
        listed
    );
}

// Covers: a list through another name of the same home wrote every row again,
// as each process compared rows with its own spelling of the path (#2660).
// The daemon uses the canonical one, and other commands the one they are
// given. Each still gets paths back in its own, also from a home that did not
// exist when it was named.
// Owner: session index reconciliation
#[test]
fn a_list_through_another_name_of_the_home_writes_nothing() {
    let base = TempDir::new().unwrap();
    let base = base.path();
    fs::create_dir(base.join("other")).unwrap();
    let cwd = TempDir::new().unwrap();
    let mut roots = vec![
        base.join("home/sessions"),
        base.join("other/../home/sessions"),
    ];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(base, base.join("link")).unwrap();
        roots.push(base.join("link/home/sessions"));
    }
    // Each saves a session, the first of them the one that makes the home.
    for root in roots.iter().rev() {
        crate::session::Session::create_in_root(root, cwd.path())
            .unwrap()
            .append_message(&Message::user_text("prompt"))
            .unwrap();
    }
    roots.push(base.join("home/sessions").canonicalize().unwrap());
    list_all_sessions(&roots[0]).unwrap();

    let other_process = Connection::open(roots[0].join("index.sqlite3")).unwrap();
    other_process.execute_batch("begin immediate").unwrap();

    let saved = roots.len() - 1;
    for root in &roots {
        let listed = list_all_sessions(root).unwrap();
        assert_eq!(
            listed
                .iter()
                .filter(|session| session.path.starts_with(root))
                .count(),
            saved,
            "{}",
            root.display()
        );
        assert_eq!(list_workspace_sessions(root, cwd.path()).unwrap(), listed);
    }
}

// Covers: moving a symlinked home while a process has its index open must not
// read as every session being deleted, which would lose their titles.
// Owner: session index reconciliation
#[cfg(unix)]
#[test]
fn a_home_moved_under_an_open_index_keeps_its_titles() {
    let base = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let [home, moved, link] = ["home", "moved", "link"].map(|name| base.path().join(name));
    fs::create_dir(&home).unwrap();
    std::os::unix::fs::symlink(&home, &link).unwrap();
    write_test_session(&link, cwd.path(), "saved", 10, "prompt");
    list_all_sessions(&link).unwrap();
    super::set_title(&link, cwd.path(), "saved", "kept").unwrap();

    fs::rename(&home, &moved).unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&moved, &link).unwrap();

    let titles = list_all_sessions(&link)
        .unwrap()
        .into_iter()
        .map(|session| session.title)
        .collect::<Vec<_>>();
    assert_eq!(titles, [Some("kept".to_owned())]);
}

// Covers: what can't be read is no evidence that a session was deleted, whose
// title only the row holds, and keeps no other session from being listed, also
// in an index not filled yet. What is gone loses its row.
// Owner: session index reconciliation
#[cfg(unix)]
#[test]
fn only_a_session_that_is_gone_loses_its_row() {
    use std::os::unix::fs::PermissionsExt as _;
    // SAFETY: geteuid takes nothing and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        // Root reads every file.
        return;
    }
    let root = TempDir::new().unwrap();
    let set_mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let saved = [
        "shut workspace",
        "shut session",
        "shut file",
        "gone",
        "gone workspace",
    ]
    .map(|id| {
        let cwd = TempDir::new().unwrap();
        let legacy = write_test_session(root.path(), cwd.path(), id, 10, "prompt");
        let dir = legacy.with_extension("");
        fs::create_dir(&dir).unwrap();
        let file = dir.join("session.jsonl");
        fs::rename(legacy, &file).unwrap();
        sync_workspace(root.path(), cwd.path()).unwrap();
        super::set_title(root.path(), cwd.path(), id, id).unwrap();
        (cwd, dir, file)
    });
    let [(_, in_shut, _), (_, shut_session, _), (_, _, shut_file), (_, gone, _), (_, in_gone, _)] =
        &saved;
    let locked = [in_shut.parent().unwrap(), shut_session, shut_file];
    // Its row is behind, so the check wants to read it.
    fs::write(shut_file, "changed").unwrap();
    fs::remove_dir_all(gone).unwrap();
    fs::remove_dir_all(in_gone.parent().unwrap()).unwrap();
    let new = TempDir::new().unwrap();
    write_test_session(root.path(), new.path(), "new", 20, "prompt");

    for path in locked {
        set_mode(path, 0o000);
    }
    let checked = fill(root.path());
    // So the temporary folder can be removed.
    for path in locked {
        set_mode(path, 0o700);
    }

    assert!(checked.unwrap());
    assert!(is_filled(&open_spelled(root.path()).unwrap()).unwrap());
    let index = open_index(root.path()).unwrap();
    let connection = index.lock().unwrap();
    let mut rows = connection
        .prepare("select id, title from sessions order by id")
        .unwrap();
    let rows = rows
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<(String, Option<String>)>>>()
        .unwrap();
    let kept = |id: &str| (id.to_owned(), Some(id.to_owned()));
    let new = ("new".to_owned(), None);
    assert_eq!(
        rows,
        [
            new,
            kept("shut file"),
            kept("shut session"),
            kept("shut workspace")
        ]
    );
}

// Covers: cross-project list must index never-synced workspace dirs
// Owner: session index
#[test]
fn list_all_sessions_discovers_unindexed_workspaces() {
    let root = TempDir::new().unwrap();
    let cwd_a = TempDir::new().unwrap();
    let cwd_b = TempDir::new().unwrap();
    write_test_session(root.path(), cwd_a.path(), "a-session", 10, "from a");
    write_test_session(root.path(), cwd_b.path(), "b-session", 20, "from b");

    let all = list_all_sessions(root.path()).unwrap();
    let ids = all
        .iter()
        .map(|summary| summary.id.as_str())
        .collect::<HashSet<_>>();
    assert!(ids.contains("a-session"));
    assert!(ids.contains("b-session"));
    assert_eq!(all.len(), 2);
}

// Covers: an exact session id finds its workspace from any workspace: a
// prefix of a saved id finds none, and a session the index has not seen yet
// is found once the miss reconciles (#1661).
// Owner: session index lookup by exact id.
#[test]
fn an_exact_id_finds_its_workspace_even_before_it_is_indexed() {
    let root = TempDir::new().unwrap();
    let cwd_a = TempDir::new().unwrap();
    let cwd_b = TempDir::new().unwrap();
    write_test_session(root.path(), cwd_a.path(), "indexed-session", 10, "from a");
    list_all_sessions(root.path()).unwrap();
    write_test_session(root.path(), cwd_b.path(), "unindexed-session", 20, "from b");

    let lookup = |id| SessionStore::workspace_of(root.path(), id).unwrap();
    assert_eq!(
        [
            lookup("indexed-session"),
            lookup("unindexed-session"),
            lookup("indexed"),
            lookup("missing"),
        ],
        [
            Some(cwd_a.path().to_path_buf()),
            Some(cwd_b.path().to_path_buf()),
            None,
            None,
        ]
    );
}

// Covers: a session that is saved but cannot be read is a failure to look it
// up, never "nothing is saved", whether its transcript or its folder is what
// does not read; once deleted, nothing is.
// Kills: forgetting a session's queued messages over a read error.
// Owner: session lookup by exact id.
#[test]
fn a_session_that_cannot_be_read_is_not_reported_gone() {
    let id = "unread-session";
    let lookups = |root: &TempDir, cwd: &TempDir| {
        [
            SessionStore::workspace_of(root.path(), id).map(|found| found.is_some()),
            SessionStore::workspaces_of(root.path(), &[id.to_owned()])
                .remove(0)
                .map(|found| found.is_some()),
            SessionStore::new(root.path(), cwd.path())
                .resolve_exact_local(id)
                .map(|found| found.is_some()),
        ]
        .map(Result::ok)
    };
    // The transcript, legacy or in its session's folder, is a directory:
    // it is there, and does not read on any system.
    for transcript in [format!("10_{id}.jsonl"), format!("10_{id}/session.jsonl")] {
        let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let workspace = session_dir_in_root(root.path(), cwd.path());
        fs::create_dir_all(workspace.join(&transcript)).unwrap();
        assert_eq!(lookups(&root, &cwd), [None; 3], "{transcript}");

        fs::remove_dir_all(&workspace).unwrap();
        assert_eq!(lookups(&root, &cwd), [Some(false); 3], "{transcript}");
    }
    // The home went away while its index is open, and an empty one is there.
    // Windows removes no open file.
    #[cfg(unix)]
    {
        let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        open_index(root.path()).unwrap();
        fs::remove_dir_all(root.path()).unwrap();
        fs::create_dir(root.path()).unwrap();
        let [of_one, of_all, _] = lookups(&root, &cwd);
        assert_eq!([of_one, of_all], [None; 2]);
    }
}

// Covers: global listing must return one canonical summary when two index rows
// point at one physical session and reconcile cannot repair the stale row.
// Owner: session index
#[test]
fn list_all_sessions_canonicalizes_duplicate_physical_path() {
    let root = TempDir::new().unwrap();
    let canonical_cwd = TempDir::new().unwrap();
    let id = "shared-session";
    let path = write_test_session(root.path(), canonical_cwd.path(), id, 30, "canonical");
    assert_eq!(list_all_sessions(root.path()).unwrap().len(), 1);

    let stale_cwd = root.path().join("missing-cwd");
    let stale_workspace_key = workspace_key(&stale_cwd);
    let stale_dir = session_dir_in_root(root.path(), &stale_cwd);
    fs::create_dir_all(&stale_dir).unwrap();
    fs::write(stale_dir.join(format!("10_{id}.jsonl")), "not json").unwrap();
    {
        let connection = open_index(root.path()).unwrap();
        let connection = connection.lock().unwrap();
        connection
            .execute(
                "insert into sessions (
                    workspace_key, cwd, id, path, created_at, updated_at, message_count
                 ) values (?1, ?2, ?3, ?4, 1, 10, 0)",
                params![
                    stale_workspace_key,
                    stale_cwd.to_string_lossy().as_ref(),
                    id,
                    path.to_string_lossy().as_ref()
                ],
            )
            .unwrap();
    }

    let all = list_all_sessions(root.path()).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].path, path);
    assert_eq!(all[0].cwd, canonical_cwd.path());

    let connection = open_index(root.path()).unwrap();
    let connection = connection.lock().unwrap();
    let row_count: i64 = connection
        .query_row("select count(*) from sessions where id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(row_count, 1, "listing must remove non-canonical rows");
}

// Covers: global reconcile must remove a missing workspace row even when its
// stored path points at a live session owned by another workspace.
// Owner: session index
#[test]
fn list_all_sessions_drops_absent_workspace_row_for_live_path() {
    let root = TempDir::new().unwrap();
    let canonical_cwd = TempDir::new().unwrap();
    let id = "shared-session";
    let path = write_test_session(root.path(), canonical_cwd.path(), id, 30, "canonical");
    assert_eq!(list_all_sessions(root.path()).unwrap().len(), 1);

    let stale_cwd = root.path().join("missing-cwd");
    let stale_workspace_key = workspace_key(&stale_cwd);
    {
        let connection = open_index(root.path()).unwrap();
        let connection = connection.lock().unwrap();
        connection
            .execute(
                "insert into sessions (
                    workspace_key, cwd, id, path, created_at, updated_at, message_count
                 ) values (?1, ?2, ?3, ?4, 1, 999, 0)",
                params![
                    stale_workspace_key,
                    stale_cwd.to_string_lossy().as_ref(),
                    id,
                    path.to_string_lossy().as_ref()
                ],
            )
            .unwrap();
    }

    let all = list_all_sessions(root.path()).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].path, path);
    assert_eq!(all[0].cwd, canonical_cwd.path());

    let connection = open_index(root.path()).unwrap();
    let connection = connection.lock().unwrap();
    let stale_count: i64 = connection
        .query_row(
            "select count(*) from sessions where workspace_key = ?1 and id = ?2",
            params![stale_workspace_key, id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stale_count, 0);
}

// Covers: an append that lands while a list or a lookup reads the transcript,
// and that no row write follows, shows in the next list. A session without a
// row is listed at once, as it was read.
// Owner: session index.
#[test]
fn an_append_during_a_read_shows_in_the_next_list() {
    type Read = fn(&Path, &Path, &Path);
    let list: Read = |root, cwd, _| drop(list_workspace_sessions(root, cwd).unwrap());
    let lookup: Read = |root, cwd, path| super::sync_session_file(root, cwd, path).unwrap();
    for (reader, read) in [("list", list), ("lookup", lookup)] {
        for has_row in [false, true] {
            let (root, cwd) = (TempDir::new().unwrap(), TempDir::new().unwrap());
            let (root, cwd) = (root.path(), cwd.path());
            let write = |prompt| write_test_session(root, cwd, "grows", 10, prompt);
            let shown = |connection: &Connection| {
                connection
                    .query_row("select last_user_message from sessions", [], |row| {
                        row.get::<_, String>(0)
                    })
                    .unwrap()
            };
            let index = open_index(root).unwrap();
            if has_row {
                write("first");
                sync_workspace(root, cwd).unwrap();
            }
            let path = write("second one");
            let during = {
                let (cwd, path) = (cwd.to_owned(), path.clone());
                move || {
                    let grown = session_transcript_contents(&cwd, "grows", 10, "third, longer");
                    fs::write(&path, grown).unwrap();
                }
            };
            AFTER_READ.set(Some(Box::new(during)));

            read(root, cwd, &path);
            assert!(AFTER_READ.take().is_none(), "{reader} read the file");
            let first = shown(&index.lock().unwrap());
            let listed = list_workspace_sessions(root, cwd).unwrap();

            let expected = if has_row { "first" } else { "second one" };
            assert_eq!(first, expected, "{reader}, has a row: {has_row}");
            assert_eq!(
                listed[0].last_user_message.as_deref(),
                Some("third, longer"),
                "{reader}, has a row: {has_row}"
            );
        }
    }
}

fn write_test_session(
    session_root: &Path,
    cwd: &Path,
    id: &str,
    created_at: u64,
    prompt: &str,
) -> PathBuf {
    let dir = session_dir_in_root(session_root, cwd);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{created_at}_{id}.jsonl"));
    fs::write(
        &path,
        session_transcript_contents(cwd, id, created_at, prompt),
    )
    .unwrap();
    path
}

fn session_transcript_contents(cwd: &Path, id: &str, created_at: u64, prompt: &str) -> String {
    super::super::persistence::test_transcript(cwd, id, created_at, &[prompt])
}

pub(super) fn test_index_record(id: &str, path: &str, first_user: &str) -> SessionIndexRecord {
    SessionIndexRecord {
        summary: SessionSummary {
            id: id.into(),
            path: PathBuf::from(path),
            cwd: PathBuf::from("/tmp/ws"),
            created_at: 1,
            updated_at: 1,
            message_count: 1,
            title: None,
            first_user_message: Some(first_user.into()),
            last_user_message: Some(first_user.into()),
            added_dirs: Vec::new(),
            origin: None,
            agent: None,
            started_by: None,
            runs_on: None,
            mark: None,
            place: None,
        },
        file_size: Some(10),
        file_mtime: Some(10),
        node_count: 0,
        branch_count: 0,
        active_leaf_id: None,
        effective_format_version: 3,
        parent_session: None,
    }
}
