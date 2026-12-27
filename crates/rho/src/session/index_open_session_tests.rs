use std::{fs, path::Path};

use pretty_assertions::assert_eq;
use rho_providers::model::Message;
use tempfile::TempDir;

use super::super::{
    delete::delete_target_in_roots, lease::BEFORE_LOCK_FILE, persistence::SessionStore,
    snapshot_store::Interrupted, DeleteOptions, Session, SessionTarget,
};
use super::{list_all_sessions, list_workspace_sessions, open_index, sync_session_file_with_hook};

/// Saves `prompt` in `session`.
fn save(session: &Session, prompt: &str) {
    session.append_message(&Message::user_text(prompt)).unwrap();
}

/// Puts `session`'s file ahead of its row: the file then says `prompt`,
/// which only a read of it finds.
fn write_ahead(session: &Session, prompt: &str) {
    let transcript = super::super::persistence::test_transcript(
        session.cwd(),
        session.id(),
        /*created_at*/ 10,
        &[prompt],
    );
    fs::write(&session.path, transcript).unwrap();
}

fn execute(root: &Path, sql: &str) {
    open_index(root)
        .unwrap()
        .lock()
        .unwrap()
        .execute_batch(sql)
        .unwrap();
}

/// The last prompt the index holds of the one session in `root`, as it is.
fn row_prompt(root: &Path) -> Option<String> {
    open_index(root)
        .unwrap()
        .lock()
        .unwrap()
        .query_row("select last_user_message from sessions", [], |row| {
            row.get(0)
        })
        .unwrap()
}

/// What brings a session's row in line before it is read.
#[derive(Clone, Copy, Debug)]
enum Reader {
    /// The list of every workspace, which a search starts from too.
    ListAll,
    ListWorkspace,
    /// A lookup by exact id in the session's workspace.
    Lookup,
}

impl Reader {
    const ALL: [Self; 3] = [Self::ListAll, Self::ListWorkspace, Self::Lookup];

    fn run(self, root: &Path, session: &Session) {
        match self {
            Self::ListAll => drop(list_all_sessions(root).unwrap()),
            Self::ListWorkspace => drop(list_workspace_sessions(root, session.cwd()).unwrap()),
            Self::Lookup => assert!(SessionStore::new(root, session.cwd())
                .resolve_exact_local(session.id())
                .unwrap()
                .is_some()),
        }
    }
}

// Covers: a list or lookup that meets a session between a save's append and
// its row write must not read the whole transcript, unless the row can't be
// listed as it is, or nothing here has written it since the session opened.
// Owner: session index reconciliation
#[test]
fn an_open_sessions_transcript_is_read_only_when_its_row_does_not_stand() {
    let row_as_is = "select 1";
    for (case, saved_since_open, damage, read) in [
        ("its row stands", true, row_as_is, false),
        ("not saved since it opened", false, row_as_is, true),
        (
            "an older rho left out its added directories",
            true,
            "update sessions set added_dirs = null",
            true,
        ),
        (
            "an older rho left out its agent",
            true,
            "update sessions set agent_starter = null",
            true,
        ),
        (
            "its row has no file size",
            true,
            "update sessions set file_size = null, file_mtime = null,
                added_dirs = json_set(added_dirs, '$.read_at', json('[null,null]')),
                agent_starter = json_set(agent_starter, '$.read_at', json('[null,null]'))",
            true,
        ),
        (
            "its row names another file",
            true,
            "update sessions set path = replace(path, 'session.jsonl', 'other.jsonl')",
            true,
        ),
        (
            "its row counts no messages",
            true,
            "update sessions set message_count = 0",
            true,
        ),
    ] {
        for reader in Reader::ALL {
            let root = TempDir::new().unwrap();
            let cwd = TempDir::new().unwrap();
            let mut session = Session::create_in_root(root.path(), cwd.path()).unwrap();
            save(&session, "saved");
            if !saved_since_open {
                let id = session.id().to_owned();
                drop(session);
                (session, _) = Session::open_by_id_in_root(root.path(), cwd.path(), &id).unwrap();
            }
            write_ahead(&session, "ahead");
            execute(root.path(), damage);

            reader.run(root.path(), &session);

            let expected = if read { "ahead" } else { "saved" };
            assert_eq!(
                row_prompt(root.path()).as_deref(),
                Some(expected),
                "{case}, {reader:?}"
            );
        }
    }
}

// Covers: once a session closes here, whatever its row missed must be read,
// since nothing in this process writes the row any more.
// Owner: session index reconciliation
#[test]
fn a_file_ahead_of_its_row_is_read_once_its_session_closes() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    save(&session, "saved");
    write_ahead(&session, "ahead");
    let prompt = || {
        list_all_sessions(root.path()).unwrap()[0]
            .last_user_message
            .clone()
    };

    let while_open = prompt();
    drop(session);

    assert_eq!(
        (while_open.as_deref(), prompt().as_deref()),
        (Some("saved"), Some("ahead"))
    );
}

// Covers: a save whose row write failed must not leave the session listed as
// it was for as long as it stays open.
// Owner: session index reconciliation
#[test]
fn a_failed_row_write_heals_while_its_session_is_open() {
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    save(&session, "saved");
    execute(
        root.path(),
        "create trigger refuse before insert on sessions
         begin select raise(abort, 'the row write fails'); end",
    );
    save(&session, "missed");
    let missed = row_prompt(root.path());
    execute(root.path(), "drop trigger refuse");

    list_all_sessions(root.path()).unwrap();

    assert_eq!(
        (missed.as_deref(), row_prompt(root.path()).as_deref()),
        (Some("saved"), Some("missed"))
    );
}

/// What a session does to its file.
#[derive(Clone, Copy, Debug)]
enum Write {
    Save,
    /// Goes back to its first prompt.
    Rewind,
}

// Covers: a save can fail or panic with its record already in the file, and
// then writes no row, so the session must not stay listed as before it for
// as long as it is open.
// Owner: session index reconciliation
#[test]
fn a_save_interrupted_after_its_append_is_listed_while_its_session_is_open() {
    for (write, how, expected) in [
        (Write::Save, Interrupted::Fails, "missed"),
        (Write::Save, Interrupted::Panics, "missed"),
        (Write::Rewind, Interrupted::Fails, "first"),
    ] {
        let root = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
        save(&session, "first");
        let first = session
            .session_tree()
            .unwrap()
            .active_leaf_id()
            .unwrap()
            .clone();
        save(&session, "second");

        session.interrupt_next_append_for_tests(how);
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match write {
            Write::Save => session.append_message(&Message::user_text("missed")),
            Write::Rewind => session.set_leaf(&first),
        }));
        assert!(!matches!(ended, Ok(Ok(()))), "{write:?}, {how:?}");
        let missed = row_prompt(root.path());
        list_all_sessions(root.path()).unwrap();

        assert_eq!(
            (missed.as_deref(), row_prompt(root.path()).as_deref()),
            (Some("second"), Some(expected)),
            "{write:?}, {how:?}"
        );
    }
}

// Covers: a session can save between a lookup's parse and its row write, and
// an older row put over the save's would stay for as long as it is open. A
// session without a row gets one all the same, for its title to go into.
// Owner: session index reconciliation
#[test]
fn a_lookup_overtaken_by_a_save_leaves_the_newer_row() {
    let row_behind = "update sessions set added_dirs = null";
    for (case, row_before, saves, writes_ahead, expected) in [
        ("saved", row_behind, true, false, "second"),
        (
            "saved, then ahead of its row",
            row_behind,
            true,
            true,
            "second",
        ),
        (
            "ahead, without a row",
            "delete from sessions",
            false,
            true,
            "first",
        ),
    ] {
        let root = TempDir::new().unwrap();
        let cwd = TempDir::new().unwrap();
        let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
        save(&session, "first");
        execute(root.path(), row_before);

        sync_session_file_with_hook(root.path(), cwd.path(), &session.path, || {
            if saves {
                save(&session, "second");
            }
            if writes_ahead {
                write_ahead(&session, "a prompt no row has yet");
            }
        })
        .unwrap();

        assert_eq!(row_prompt(root.path()).as_deref(), Some(expected), "{case}");
    }
}

// Covers: a lookup that read a session before its delete must not put the
// deleted text back into the index once the delete has cleared it.
// Owner: session index reconciliation
#[test]
fn a_lookup_overtaken_by_a_delete_writes_no_row() {
    let root = TempDir::new().unwrap();
    let subagents = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    save(&session, "deleted text");
    let target = SessionTarget::new(session.id(), cwd.path());
    let transcript = session.path.clone();
    drop(session);
    execute(root.path(), "update sessions set added_dirs = null");

    sync_session_file_with_hook(root.path(), cwd.path(), &transcript, || {
        let options = DeleteOptions::default();
        delete_target_in_roots(root.path(), subagents.path(), &target, &options).unwrap();
    })
    .unwrap();

    let rows: i64 = open_index(root.path())
        .unwrap()
        .lock()
        .unwrap()
        .query_row("select count(*) from sessions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

// Covers: opening a session waits for the disk; a list and a save must not
// wait for that open, or one slow disk call stops them all.
// Owner: session lease
#[test]
fn an_open_waiting_for_the_disk_holds_up_no_list_or_save() {
    const TRIPWIRE: std::time::Duration = std::time::Duration::from_secs(60);
    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    // Shared, as a clone or drop of a session waits for the open.
    let session = std::sync::Arc::new(Session::create_in_root(root.path(), cwd.path()).unwrap());
    save(&session, "first");
    let steps = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = std::rc::Rc::clone(&steps);
    let list_root = root.path().to_owned();
    BEFORE_LOCK_FILE.set(Some(Box::new(move || {
        let (done, step) = std::sync::mpsc::channel();
        let (root, session) = (list_root.clone(), std::sync::Arc::clone(&session));
        std::thread::spawn(move || {
            list_all_sessions(&root).unwrap();
            let _ = done.send("listed");
            save(&session, "second");
            let _ = done.send("saved");
        });
        *seen.borrow_mut() = [(); 2].map(|()| step.recv_timeout(TRIPWIRE)).to_vec();
    })));

    let opened = Session::create_in_root(root.path(), cwd.path());

    BEFORE_LOCK_FILE.set(None);
    opened.unwrap();
    assert_eq!(*steps.borrow(), vec![Ok("listed"), Ok("saved")]);
}

// Covers: a process may name its home two ways, as a daemon whose RHO_HOME is a
// link does. A write under one name must not cost a save under the other its
// row, nor a check under it take each open session for one behind its file.
// Owner: session index
#[test]
fn two_names_of_the_home_share_its_writer_and_open_sessions() {
    let base = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    fs::create_dir(base.path().join("other")).unwrap();
    let root = base.path().join("home/sessions");
    let other_name = base.path().join("other/../home/sessions");
    let session = Session::create_in_root(&root, cwd.path()).unwrap();
    save(&session, "first");

    execute(&other_name, "begin immediate");
    save(&session, "saved");
    write_ahead(&session, "ahead");
    list_all_sessions(&other_name).unwrap();

    assert_eq!(row_prompt(&root).as_deref(), Some("saved"));
}
