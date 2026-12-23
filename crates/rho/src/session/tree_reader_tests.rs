use std::{fs, io::Write as _};

use pretty_assertions::assert_eq;
use rho_protocol::{AgentRuntime, ContextHandoff, HandoffSide};
use rho_providers::model::{Message, ModelIdentity};
use rho_sdk::{CompactionState, Revision, SessionId, SessionSnapshot};

use super::{read_saved_tree, TreeReader};
use crate::session::{
    lease::{self, LeasePurpose},
    persistence::SessionEntry,
    Session, SessionEngine,
};

// Covers: a session that closes while its tree is read lets go of its file
// at once, so a delete that closed it is not refused, and reads as closed
// from then on.
// Owner: session store tree reader.
#[test]
fn a_read_under_way_keeps_no_closed_session_from_being_deleted() {
    let root = tempfile::tempdir().unwrap();
    let id = "tree-reader";
    let session = Session::create_with_id_in_root_for_test(root.path(), root.path(), id).unwrap();
    let reader = TreeReader::of(&session);
    let delete = || {
        lease::acquire(root.path(), root.path(), id, LeasePurpose::Delete)
            .map(drop)
            .map_err(|error| error.to_string())
    };

    let during = reader
        .with_tree(|_| {
            drop(session);
            Ok(delete())
        })
        .unwrap();
    let after = reader.with_tree(|_| Ok(())).unwrap();

    assert_eq!((during, after), (Some(Ok(())), None));
}

fn save(session: &Session, revision: u64, prompt: &str) {
    session
        .save_snapshot(
            &snapshot(session, revision, prompt, CompactionState::default()),
            &[Message::user_text(prompt)],
        )
        .unwrap();
}

fn snapshot(
    session: &Session,
    revision: u64,
    prompt: &str,
    compaction: CompactionState,
) -> SessionSnapshot {
    SessionSnapshot::new(
        SessionId::from_string(session.id().to_owned()).unwrap(),
        Revision::from_u64(revision),
        vec![Message::user_text(prompt)],
        ModelIdentity::new("test", "test", "model"),
        compaction,
    )
}

// Covers: a file read while its session saves, or after a crash cut a save
// off, has the tree of the saves before, wherever the last one is cut, also
// within a character; a damaged line is an error. The session opens to the
// same, and reading leaves the file as it was.
// Owner: session store tree reader.
#[test]
fn a_file_cut_off_or_damaged_reads_as_the_session_opens() {
    let root = tempfile::tempdir().unwrap();
    let session = Session::create_in_root(root.path(), root.path()).unwrap();
    save(&session, 1, "first");
    let whole = fs::read(session.path()).unwrap();
    save(&session, 2, "caf\u{e9}");
    let saved = fs::read(session.path()).unwrap();
    let (id, path) = (session.id().to_owned(), session.path().to_path_buf());
    drop(session);
    let within = |text: &str| {
        let at = saved
            .windows(text.len())
            .rposition(|part| part == text.as_bytes());
        at.unwrap() + 1
    };
    let damaged = [&whole[..], b"{\"type\": nonsense}\n"].concat();
    let cases = [
        ("whole", saved.clone(), Some(2)),
        (
            "without its last newline",
            saved[..saved.len() - 1].to_vec(),
            Some(2),
        ),
        (
            "cut within the save",
            saved[..whole.len() + 20].to_vec(),
            Some(1),
        ),
        (
            "cut within a character",
            saved[..within("\u{e9}")].to_vec(),
            Some(1),
        ),
        ("a damaged line", damaged, None),
    ];

    for (name, contents, nodes) in cases {
        fs::File::create(&path)
            .unwrap()
            .write_all(&contents)
            .unwrap();
        let read = read_saved_tree(&path)
            .ok()
            .map(|tree| tree.expect("Rho runs it").facts().node_count);
        let unchanged = fs::read(&path).unwrap() == contents;
        let opened = Session::open_by_id_in_root(root.path(), root.path(), &id)
            .ok()
            .map(|(session, _)| session.tree_facts().unwrap().node_count);
        assert_eq!((read, opened, unchanged), (nodes, nodes, true), "{name}");
    }
}

// Covers: the file of a session another runtime runs, created on it or
// moved to it by a handoff, reads as no tree, so an unloaded one is refused
// as a loaded one is; one Rho's loop runs reads as its tree.
// Owner: session store tree reader.
#[test]
fn a_session_another_runtime_runs_reads_as_no_tree() {
    let root = tempfile::tempdir().unwrap();
    let created = |engine: Option<SessionEngine>| {
        let session = Session::create_in_root(root.path(), root.path()).unwrap();
        let contents = fs::read_to_string(session.path()).unwrap();
        let mut header = serde_json::from_str(contents.lines().next().unwrap()).unwrap();
        let SessionEntry::Session { engine: saved, .. } = &mut header else {
            panic!("the file starts with its header");
        };
        *saved = engine;
        let header = serde_json::to_string(&header).unwrap();
        fs::write(session.path(), format!("{header}\n")).unwrap();
        session
    };
    let moved = created(None);
    save(&moved, 1, "first");
    let side = |runtime| HandoffSide::new(runtime, None);
    moved
        .save_handoff_for_tests(
            &snapshot(
                &moved,
                2,
                "summary",
                CompactionState::from_parts(1, 1, Some(Revision::from_u64(2))),
            ),
            ContextHandoff::new(side(AgentRuntime::Rho), side(AgentRuntime::ClaudeCli)),
        )
        .unwrap();

    let has_tree = [created(None), created(Some(SessionEngine::Unknown)), moved]
        .map(|session| read_saved_tree(session.path()).unwrap().is_some());

    assert_eq!(has_tree, [true, false, false]);
}
