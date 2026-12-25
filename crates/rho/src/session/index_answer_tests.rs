use std::{
    fs,
    path::{Path, PathBuf},
};

use pretty_assertions::assert_eq;
use rusqlite::{params, Connection};
use tempfile::TempDir;

use super::super::{list_all_sessions, open_index, set_title};
use super::list_indexed;
use crate::session::{
    persistence::{session_dir_in_root, test_transcript},
    SessionSummary,
};

const MARK: &str = r#"{"kind":"pinned","at":7}"#;

/// A session root with two indexed sessions in one workspace: `plain`, and
/// `titled`, which has a title and a mark. A third, `elsewhere`, is in
/// another workspace.
struct Store {
    base: TempDir,
    cwd: PathBuf,
}

impl Store {
    fn new() -> Self {
        let base = TempDir::new().unwrap();
        let cwd = base.path().join("work");
        let store = Self { base, cwd };
        let root = store.root();
        for (id, created_at) in [("plain", 10), ("titled", 20)] {
            store.write(id, created_at, &["first prompt"]);
        }
        store.write_in(&store.base.path().join("other"), "elsewhere", 5, 5, &["hi"]);
        list_all_sessions(&root).unwrap();
        set_title(&root, &store.cwd, "titled", "a title").unwrap();
        store.sql(&format!(
            "update sessions set mark = '{MARK}' where id = 'titled'"
        ));
        store
    }

    fn root(&self) -> PathBuf {
        self.base.path().join("sessions")
    }

    fn write(&self, id: &str, created_at: u64, prompts: &[&str]) {
        self.write_at(id, created_at, created_at, prompts);
    }

    fn write_at(&self, id: &str, created_at: u64, saved_at: u64, prompts: &[&str]) {
        self.write_in(&self.cwd, id, created_at, saved_at, prompts);
    }

    fn write_in(&self, cwd: &Path, id: &str, created_at: u64, saved_at: u64, prompts: &[&str]) {
        let folder = session_dir_in_root(&self.root(), cwd).join(format!("{created_at}_{id}"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("session.jsonl"),
            test_transcript(cwd, id, saved_at, prompts),
        )
        .unwrap();
    }

    fn sql(&self, sql: &str) {
        let connection = open_index(&self.root()).unwrap();
        connection.lock().unwrap().execute_batch(sql).unwrap();
    }

    /// A copy of the root, whose index this process has not opened, as after
    /// a move and a restart.
    fn moved(&self) -> PathBuf {
        let moved = self.base.path().join("moved");
        copy_dir(&self.root(), &moved);
        moved
    }

    /// [`Self::moved`], with rows that name it, as if it had always been
    /// there.
    fn restarted(&self) -> PathBuf {
        let (old, moved) = (self.root().canonicalize().unwrap(), self.moved());
        let index = Connection::open(moved.join("index.sqlite3")).unwrap();
        index
            .execute(
                "update sessions set path = replace(path, ?1, ?2)",
                params![
                    old.to_str().unwrap(),
                    moved.canonicalize().unwrap().to_str().unwrap()
                ],
            )
            .unwrap();
        moved
    }
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to);
        } else if !entry.file_name().to_string_lossy().ends_with("-shm") {
            // SQLite makes that file again, and Windows locks it.
            fs::copy(entry.path(), &to).unwrap();
        }
    }
}

fn remove_index(root: &Path) {
    for suffix in ["", "-wal"] {
        fs::remove_file(root.join(format!("index.sqlite3{suffix}"))).unwrap();
    }
}

// Covers: a list answered from the index must have every session, whole, that
// one that reconciles first has, whatever is wrong with the index: read
// without looking at the disk, these list none, some, or some without their
// agent.
// Owner: session index list
#[test]
fn an_indexed_list_is_complete_whatever_the_index_lacks() {
    type Break = fn(&Store) -> PathBuf;
    let cases: [(&str, usize, Break); 10] = [
        ("nothing", 3, Store::root),
        ("no row", 4, |store| {
            store.write("unindexed", 30, &["never indexed"]);
            store.root()
        }),
        ("row from before the first message", 4, |store| {
            store.write("prompted", 30, &[]);
            list_all_sessions(&store.root()).unwrap();
            store.write("prompted", 30, &["first prompt"]);
            store.root()
        }),
        ("row an older rho inserted", 3, |store| {
            store.sql("update sessions set agent_starter = null, added_dirs = null");
            store.root()
        }),
        ("row an older rho updated", 3, |store| {
            store.sql(
                "update sessions set agent_starter =
                    json_set(agent_starter, '$.agent', 'stale', '$.read_at[0]', 1)",
            );
            store.root()
        }),
        ("deleted folder", 2, |store| {
            let dir = session_dir_in_root(&store.root(), &store.cwd);
            fs::remove_dir_all(dir.join("10_plain")).unwrap();
            store.root()
        }),
        ("row of a session since replaced", 3, |store| {
            let dir = session_dir_in_root(&store.root(), &store.cwd);
            fs::remove_dir_all(dir.join("10_plain")).unwrap();
            store.write("plain", 40, &["another prompt"]);
            store.root()
        }),
        ("moved root", 3, Store::moved),
        ("deleted index", 3, |store| {
            let root = store.moved();
            remove_index(&root);
            root
        }),
        ("old schema", 3, |store| {
            store.sql(
                "update sessions set origin = null, agent_starter = null;
                 pragma user_version = 2",
            );
            store.restarted()
        }),
    ];
    for (missing, sessions, break_index) in cases {
        let store = Store::new();
        let root = break_index(&store);

        let indexed = list_indexed(&root, None).unwrap();
        let in_workspace = list_indexed(&root, Some(&store.cwd)).unwrap();

        let reconciled = list_all_sessions(&root).unwrap();
        assert_eq!(reconciled.len(), sessions, "{missing}");
        assert_eq!(indexed, reconciled, "{missing}");
        let here = reconciled
            .into_iter()
            .filter(|session| session.cwd == store.cwd)
            .collect::<Vec<_>>();
        assert_eq!(in_workspace, here, "{missing}, in its workspace");
    }
}

// Covers: a list empty for good once the home moves under a running daemon
// and is still reached by the link it was opened through.
// Owner: session index list
#[cfg(unix)]
#[test]
fn a_home_moved_behind_its_link_still_lists() {
    let store = Store::new();
    let [link, moved] = ["link", "moved"].map(|name| store.base.path().join(name));
    std::os::unix::fs::symlink(store.root(), &link).unwrap();
    let before = list_indexed(&link, None).unwrap();

    fs::rename(store.root(), &moved).unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&moved, &link).unwrap();

    assert_eq!(before.len(), 3);
    assert_eq!(list_indexed(&link, None).unwrap(), before);
}

// Covers: a session saved since its row is listed where its transcript's age
// puts it: at the row's older time, the reconcile between two pages would
// move it off the page still to come.
// Owner: session index list
#[test]
fn a_row_behind_its_transcript_is_listed_by_the_files_age() {
    let store = Store::new();
    let before = list_indexed(&store.root(), None).unwrap();
    // Newest by its entries as well as its age, since the first list's own
    // reconcile may read it before the second list.
    store.write_at("plain", 10, 30, &["first prompt", "second prompt"]);

    let listed = list_indexed(&store.root(), None).unwrap();

    let ids = |sessions: &[SessionSummary]| {
        sessions
            .iter()
            .map(|session| session.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (ids(&before), ids(&listed)),
        (
            vec!["titled".into(), "plain".into(), "elsewhere".into()],
            vec!["plain".into(), "titled".into(), "elsewhere".into()]
        )
    );
}
