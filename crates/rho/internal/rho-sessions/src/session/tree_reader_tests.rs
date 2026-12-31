use std::{fs, io::Write as _, path::PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{AgentRuntime, ContextHandoff, HandoffSide, PermissionMode};
use rho_providers::model::{Message, ModelIdentity};
use rho_sdk::{CompactionState, Revision, SessionId, SessionSnapshot};

use super::{read_saved_tree, with_tree_at, KeptByAgent, TreeReader};
use crate::session::{
    lease::{self, LeasePurpose},
    persistence::SessionEntry,
    RunArtifacts, Session, SessionEngine,
};
use rho_other_agents::{
    agent_runtime::AgentRuntime as Runtime,
    subagent::{self, RunStatus, RESULT_FILE_NAME},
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

// Covers: a message a search never finds, as one of two sessions open on a file
// saved it while the other's tree was read; and a side chat, which opens a
// working session's file a second time, making each search read all of it again.
// Owner: session store tree reader.
#[test]
fn a_file_open_twice_reads_as_last_saved_from_the_first() {
    let root = tempfile::tempdir().unwrap();
    let first = Session::create_in_root(root.path(), root.path()).unwrap();
    save(&first, 1, "one");
    let open_again = || Session::open_by_id_in_root(root.path(), root.path(), &first.id);
    let (second, _) = open_again().unwrap();
    let path = first.path().to_owned();
    let nodes = |during: &dyn Fn()| {
        with_tree_at(&path, |tree| {
            during();
            Ok(tree.nodes_in_storage_order().count())
        })
        .unwrap()
    };
    let is_read_from = |session: &Session| {
        with_tree_at(&path, |_| Ok(session.write_lock.try_lock().is_err())).unwrap()
    };

    // Else the saves below would wait for the lock that the read holds.
    assert!(is_read_from(&first));
    // The first's tree is cached at one save, then loaded at the next.
    let seen = [2, 3].map(|revision| nodes(&|| save(&second, revision, "more")));
    assert_eq!((seen, nodes(&|| ())), ([1, 2], 3));

    drop(first);
    assert!(is_read_from(&second));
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
        let read = read_saved_tree(root.path(), &path)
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
// moved to it by a handoff, reads as no tree but names the runtime, a single
// run's from the run's status; one Rho's loop runs reads as its tree.
// Owner: session store tree reader.
#[test]
fn a_session_another_runtime_runs_reads_as_no_tree_but_its_runtime() {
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
            crate::session::tree::HandoffAgent::Runtimes,
        )
        .unwrap();

    let run = root.path().join("run");
    fs::create_dir(&run).unwrap();
    let status = RunStatus {
        runtime: Some(Runtime::Devin.into()),
        ..RunStatus::default()
    };
    subagent::write_status(&run.join(RESULT_FILE_NAME), &status).unwrap();
    let artifacts = |name: &str| RunArtifacts::try_from(PathBuf::from(name)).unwrap();
    let permission_mode = PermissionMode::Plan;
    let ran = |name| SessionEngine::Acp {
        artifacts: artifacts(name),
        permission_mode,
    };
    let opened_on = |runtime| SessionEngine::AgentSession {
        artifacts: artifacts("agent"),
        permission_mode,
        runtime,
    };
    let cases = [
        ("rho's loop", created(None), None),
        ("a handoff", moved, Some(Some(Runtime::ClaudeCli))),
        (
            "opened on it",
            created(Some(opened_on(AgentRuntime::Antigravity))),
            Some(Some(Runtime::Antigravity)),
        ),
        (
            "a run",
            created(Some(ran("run"))),
            Some(Some(Runtime::Devin)),
        ),
        (
            "a run with no status",
            created(Some(ran("gone"))),
            Some(None),
        ),
        (
            "a runtime of a later rho",
            created(Some(opened_on(AgentRuntime::Unknown))),
            Some(None),
        ),
        (
            "an engine of a later rho",
            created(Some(SessionEngine::Unknown)),
            Some(None),
        ),
    ];

    for (name, session, kept) in cases {
        let read = read_saved_tree(root.path(), session.path()).unwrap();
        assert_eq!(read.err(), kept.map(KeptByAgent), "{name}");
    }
}
