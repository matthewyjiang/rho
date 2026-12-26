use std::{
    fs,
    path::{Path, PathBuf},
};

use rusqlite::{params, Connection};
use tempfile::TempDir;

use super::{
    matching_sessions_any_workspace, migrate_index, migrate_index_with_hook, open_index,
    schema_parts, validate_index_columns, walked, ID_PREFIX_MATCH, INDEX_SCHEMA_VERSION,
};

/// Commits one minimal session row, to force a WAL write or seed a migration.
pub(super) fn insert_placeholder_session(connection: &Connection, id: &str) {
    connection
        .execute(
            "insert into sessions (
                workspace_key, cwd, id, path, created_at, updated_at, message_count
             ) values ('ws', '/tmp/ws', ?1, '/tmp/ws/' || ?1 || '.jsonl', 1, 1, 0)",
            [id],
        )
        .unwrap();
}

const INDEX_V0: &str = include_str!("fixtures/index-v0.sql");
const INDEX_V1: &str = include_str!("fixtures/index-v1.sql");
const INDEX_V2: &str = include_str!("fixtures/index-v2.sql");

// Covers: a lookup by id read every row of the index, titles and messages
// too, as SQLite can use no index for a `substr` match; the daemon does one
// for each unloaded session a request names, as each row of a client's pull
// request list, so a page of them reread the whole index once per row.
// Owner: session index
#[test]
fn an_id_lookup_searches_the_id_index_and_matches_prefixes_only() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate_index(&mut connection).unwrap();
    for id in ["a", "ab", "abc", "abd", "b"] {
        insert_placeholder_session(&connection, id);
    }
    let plan = connection
        .prepare(&format!(
            "explain query plan select path from sessions where {ID_PREFIX_MATCH}"
        ))
        .unwrap()
        .query_map(["ab"], |row| row.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|step| step.starts_with("SEARCH sessions USING")
                && step.contains("sessions_id_idx")),
        "{plan:?}"
    );
    let matched = connection
        .prepare(&format!(
            "select id from sessions where {ID_PREFIX_MATCH} order by id"
        ))
        .unwrap()
        .query_map(["ab"], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(matched, ["ab", "abc", "abd"]);
}

// Covers: every older index migrates, keeps titles (which transcripts cannot
// rebuild), and drops its rows' file stamps so the next sync re-summarizes
// them, backfilling tree facts and header origins.
// Owner: session index
#[test]
fn every_supported_index_fixture_migrates_transactionally() {
    for (source_version, fixture, title) in [
        (0, INDEX_V0, None),
        (1, INDEX_V1, Some("fixture title")),
        (2, INDEX_V2, Some("fixture title")),
    ] {
        let mut connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(fixture).unwrap();
        let before: u32 = connection
            .query_row("pragma user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(before, source_version);

        migrate_index(&mut connection).unwrap();

        let after: u32 = connection
            .query_row("pragma user_version", [], |row| row.get(0))
            .unwrap();
        let row: (Option<String>, Option<i64>) = connection
            .query_row(
                "select title, file_size from sessions where id = 'fixture-session'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (after, row),
            (INDEX_SCHEMA_VERSION, (title.map(str::to_owned), None)),
            "migrating index version {source_version}"
        );
        validate_index_columns(&connection).unwrap();
    }
}

// Covers: a list of an index no walk has compared with the files must wait for
// one. That holds for one without the table, which every older Rho leaves,
// one whose rows a newer schema has made stale, and one moved with its home.
// Owner: session index (walked)
#[test]
fn only_a_walk_of_this_index_as_it_is_counts() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate_index(&mut connection).unwrap();
    let (home, moved) = (Path::new("/home/sessions"), Path::new("/moved/sessions"));
    let recorded = |connection: &Connection| {
        [home, moved].map(|root| walked::is_recorded(connection, root).unwrap())
    };

    let without_table = recorded(&connection);
    walked::record(&connection, home).unwrap();
    walked::record(&connection, home).unwrap();
    let after_walk = recorded(&connection);
    migrate_index(&mut connection).unwrap();
    let after_open = recorded(&connection);
    connection
        .execute(
            "update whole_walks set schema_version = ?1",
            [INDEX_SCHEMA_VERSION - 1],
        )
        .unwrap();

    assert_eq!(
        [without_table, after_walk, after_open, recorded(&connection)],
        [[false; 2], [true, false], [true, false], [false; 2]]
    );
}

// Covers: an index of the current version that an older build made, without
// the parts added since under the same version, still gets them.
// Owner: session index
#[test]
fn a_current_version_index_gains_its_missing_parts() {
    let mut fresh = Connection::open_in_memory().unwrap();
    migrate_index(&mut fresh).unwrap();
    let complete = schema_parts(&fresh).unwrap();

    for missing in [
        "alter table sessions drop column mark",
        "drop trigger search_session_update",
        "drop table search_journal_identity",
        "drop index sessions_parent_idx",
    ] {
        let mut older = Connection::open_in_memory().unwrap();
        migrate_index(&mut older).unwrap();
        older.execute_batch(missing).unwrap();
        assert_ne!(schema_parts(&older).unwrap(), complete, "{missing}");

        migrate_index(&mut older).unwrap();

        assert_eq!(schema_parts(&older).unwrap(), complete, "{missing}");
    }
}

#[test]
fn rejects_newer_and_malformed_index_schemas() {
    let mut newer = Connection::open_in_memory().unwrap();
    newer
        .pragma_update(None, "user_version", INDEX_SCHEMA_VERSION + 1)
        .unwrap();
    let error = migrate_index(&mut newer).unwrap_err();
    assert!(error
        .to_string()
        .contains("unsupported session index schema"));

    let mut malformed = Connection::open_in_memory().unwrap();
    malformed
        .execute_batch(
            "pragma user_version = 1;
             create table sessions (workspace_key text not null);",
        )
        .unwrap();
    let error = migrate_index(&mut malformed).unwrap_err();
    assert!(error.to_string().contains("malformed session index schema"));
}

#[test]
fn failed_index_migration_rolls_back_every_schema_change() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(INDEX_V0).unwrap();

    let error = migrate_index_with_hook(&mut connection, |_| {
        anyhow::bail!("injected migration failure")
    })
    .unwrap_err();

    assert!(error.to_string().contains("injected migration failure"));
    let version: u32 = connection
        .query_row("pragma user_version", [], |row| row.get(0))
        .unwrap();
    let mut statement = connection.prepare("pragma table_info(sessions)").unwrap();
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(version, 0);
    assert!(!columns.iter().any(|column| column == "title"));
    assert!(!columns.iter().any(|column| column == "first_user_message"));
}

#[test]
fn matching_sessions_any_workspace_dedupes_same_path_across_cwds() {
    let root = TempDir::new().unwrap();
    let session_path = root.path().join("session.jsonl");
    fs::write(&session_path, "").unwrap();
    let path = session_path.to_string_lossy().to_string();
    let id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

    {
        let connection = open_index(root.path()).unwrap();
        let connection = connection.lock().unwrap();
        // Same session file indexed under two workspace keys with different cwds.
        for (workspace_key, cwd, updated_at) in [
            ("ws-stale", "/tmp/old-workspace", 10_i64),
            ("ws-fresh", "/tmp/new-workspace", 20_i64),
        ] {
            connection
                .execute(
                    "insert into sessions (
                        workspace_key, cwd, id, path, created_at, updated_at, message_count
                     ) values (?1, ?2, ?3, ?4, 1, ?5, 0)",
                    params![workspace_key, cwd, id, path.as_str(), updated_at],
                )
                .unwrap();
        }
    }

    let matches = matching_sessions_any_workspace(root.path(), "aaaaaaaa").unwrap();
    assert_eq!(
        matches,
        vec![(session_path, PathBuf::from("/tmp/new-workspace"))],
        "one path with differing indexed cwds must resolve as a single match"
    );
}

// Covers: an index written by an older Rho (rollback journal) keeps its rows
// and is switched to WAL + synchronous=NORMAL for the per-save upsert.
// Owner: session index
#[test]
fn existing_rollback_journal_index_reopens_in_wal_with_rows_intact() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("index.sqlite3");
    {
        let mut legacy = Connection::open(&path).unwrap();
        migrate_index(&mut legacy).unwrap();
        insert_placeholder_session(&legacy, "legacy-id");
        let mode: String = legacy
            .query_row("pragma journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "delete");
    }

    let connection = open_index(root.path()).unwrap();
    let connection = connection.lock().unwrap();
    let settings: (String, i64, Vec<String>) = (
        connection
            .query_row("pragma journal_mode", [], |row| row.get(0))
            .unwrap(),
        connection
            .query_row("pragma synchronous", [], |row| row.get(0))
            .unwrap(),
        connection
            .prepare("select id from sessions")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap(),
    );
    assert_eq!(settings, ("wal".into(), 1, vec!["legacy-id".into()]));
}

// Covers: WAL sidecars hold uncheckpointed index rows, so they must be as
// private as the index itself.
// Owner: session index
#[cfg(unix)]
#[test]
fn index_and_wal_sidecars_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let root = TempDir::new().unwrap();
    let connection = open_index(root.path()).unwrap();
    insert_placeholder_session(&connection.lock().unwrap(), "id");

    let modes = ["index.sqlite3", "index.sqlite3-wal", "index.sqlite3-shm"].map(|name| {
        let mode = fs::metadata(root.path().join(name))
            .unwrap()
            .permissions()
            .mode();
        (name, mode & 0o777)
    });
    assert_eq!(
        modes,
        [
            ("index.sqlite3", 0o600),
            ("index.sqlite3-wal", 0o600),
            ("index.sqlite3-shm", 0o600),
        ]
    );
}
