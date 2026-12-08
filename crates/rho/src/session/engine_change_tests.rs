use std::fs;

use pretty_assertions::assert_eq;
use rho_protocol::{AgentRuntime, ContextHandoff, HandoffSide, ModelRef};
use rho_providers::model::{Message, ModelIdentity};
use rho_sdk::{CompactionState, Revision, SessionId, SessionSnapshot};

use super::super::{persistence::SessionEntry, tree::SessionTree, Session};

fn rho_on(model: &str) -> HandoffSide {
    HandoffSide::new(
        AgentRuntime::Rho,
        Some(ModelRef {
            provider: "test".into(),
            model: model.into(),
        }),
    )
}

fn claude() -> HandoffSide {
    HandoffSide::new(AgentRuntime::ClaudeCli, None)
}

fn snapshot(
    session: &Session,
    revision: u64,
    history: &[Message],
    compaction: CompactionState,
) -> SessionSnapshot {
    SessionSnapshot::new(
        SessionId::from_string(session.id().to_owned()).unwrap(),
        Revision::from_u64(revision),
        history.to_vec(),
        ModelIdentity::new("test", "test", "outgoing"),
        compaction,
    )
}

/// The compaction state of a session's `count`th compaction, which each
/// handoff's node changes.
fn compacted(count: u64) -> CompactionState {
    CompactionState::from_parts(count, 1, Some(Revision::from_u64(count + 1)))
        .with_last_compaction_tokens(40, 10)
}

fn header(session: &Session) -> SessionEntry {
    let contents = fs::read_to_string(session.path()).unwrap();
    serde_json::from_str(contents.lines().next().unwrap()).unwrap()
}

fn header_version(session: &Session) -> u32 {
    match header(session) {
        SessionEntry::Session { version, .. } => version,
        _ => panic!("the file starts with its header"),
    }
}

// Covers: a handoff that moves a session's turns to another runtime raises
// the header to version 6 before its node, which older releases refuse,
// also for a version 4 file, whose rows still read; one that keeps the
// runtime leaves the header, which older releases read as a compaction.
// Saves after the rewrite append and reopen as before.
// Owner: session engine change.
#[test]
fn a_handoff_to_another_runtime_raises_the_header() {
    let cases = [
        ("another model keeps the header", 5, rho_on("incoming"), 5),
        ("another runtime raises the header", 5, claude(), 6),
        ("a version 4 file raised keeps its rows", 4, claude(), 6),
    ];
    let shown = vec![
        Message::user_text("do the task"),
        Message::assistant_text("done"),
        Message::assistant_text("next"),
    ];

    for (name, created_version, to, expected_version) in cases {
        let (root, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
        let mut created = header(&session);
        let SessionEntry::Session { version, .. } = &mut created else {
            panic!("the file starts with its header");
        };
        *version = created_version;
        fs::write(
            session.path(),
            format!("{}\n", serde_json::to_string(&created).unwrap()),
        )
        .unwrap();
        session.cache_loaded_tree(SessionTree::load(session.path()).unwrap());

        let answered = [shown[0].clone(), shown[1].clone()];
        session
            .save_snapshot(
                &snapshot(&session, 1, &answered, CompactionState::default()),
                &answered,
            )
            .unwrap();
        let summarized = [Message::user_text("summary")];
        session
            .save_handoff_for_tests(
                &snapshot(&session, 2, &summarized, compacted(1)),
                ContextHandoff::new(rho_on("outgoing"), to),
            )
            .unwrap();
        let next = [summarized[0].clone(), shown[2].clone()];
        session
            .save_snapshot(&snapshot(&session, 3, &next, compacted(1)), &next[1..])
            .unwrap();
        let id = session.id().to_owned();
        drop(session);

        let (reopened, _) = Session::open_by_id_in_root(root.path(), cwd.path(), &id).unwrap();
        let rows: Vec<Message> = reopened
            .active_display_history()
            .unwrap()
            .into_iter()
            .map(|row| row.message)
            // The handoff's own row, which the tree draws.
            .filter(|message| !matches!(message, Message::System(_)))
            .collect();
        assert_eq!(
            (header_version(&reopened), rows),
            (expected_version, shown.clone()),
            "{name}"
        );
    }
}

// Covers: the latest handoff on the active branch names the runtime that
// runs the session's turns: none before any handoff, the newer of two, and
// none again once the branch selected is one from before them.
// Owner: session engine change.
#[test]
fn the_latest_handoff_on_the_active_branch_names_the_runtime() {
    let (root, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    let mut seen = Vec::new();

    let answered = [
        Message::user_text("do the task"),
        Message::assistant_text("done"),
    ];
    session
        .save_snapshot(
            &snapshot(&session, 1, &answered, CompactionState::default()),
            &answered,
        )
        .unwrap();
    let before = session
        .with_session_tree(|tree| Ok(tree.active_leaf_id().cloned()))
        .unwrap()
        .unwrap();
    seen.push(session.handed_off_runtime().unwrap());
    let summarized = [Message::user_text("summary")];
    for (count, (from, to)) in [(rho_on("outgoing"), claude()), (claude(), rho_on("back"))]
        .into_iter()
        .enumerate()
    {
        let count = count as u64 + 1;
        session
            .save_handoff_for_tests(
                &snapshot(&session, count + 1, &summarized, compacted(count)),
                ContextHandoff::new(from, to),
            )
            .unwrap();
        seen.push(session.handed_off_runtime().unwrap());
    }
    session.set_leaf(&before).unwrap();
    seen.push(session.handed_off_runtime().unwrap());

    assert_eq!(
        seen,
        [
            None,
            Some(AgentRuntime::ClaudeCli),
            Some(AgentRuntime::Rho),
            None
        ]
    );
}
