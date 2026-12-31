use std::fs;

use pretty_assertions::assert_eq;
use rho_protocol::{AgentRuntime, ContextHandoff, HandoffSide, ModelRef};
use rho_providers::model::{Message, ModelIdentity};
use rho_sdk::{CompactionState, Revision, SessionId, SessionSnapshot};

use super::super::{
    append_cursor::CacheStamp,
    persistence::SessionEntry,
    tree::{HandoffAgent, SessionNodeKind, SessionTree},
    RunArtifacts, Session, SessionEngine,
};
use super::engine_after;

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
// runtime leaves the header, which older releases read as a compaction. One
// that keeps the session's agent raises it to version 7, also from 6, which
// releases that would run the runtime's own agent refuse.
// Saves after the rewrite append and reopen as before.
// Owner: session engine change.
#[test]
fn a_handoff_to_another_runtime_raises_the_header() {
    use HandoffAgent::{Runtimes, Sessions};
    let cases = [
        ("another model", 5, rho_on("incoming"), Runtimes, 5),
        ("another runtime", 5, claude(), Runtimes, 6),
        ("a version 4 file keeps its rows", 4, claude(), Runtimes, 6),
        ("its agent kept", 5, claude(), Sessions, 7),
        ("its agent kept after a switch", 6, claude(), Sessions, 7),
    ];
    let shown = vec![
        Message::user_text("do the task"),
        Message::assistant_text("done"),
        Message::assistant_text("next"),
    ];

    for (name, created_version, to, agent, expected_version) in cases {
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
        let stamp = CacheStamp::of(session.path());
        session.cache_loaded_tree(SessionTree::load(session.path()).unwrap(), stamp);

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
                agent,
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
                HandoffAgent::Runtimes,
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

/// The display rows of `rows` a person wrote or an agent replied, without
/// the handoff's own row, which the tree draws.
fn conversation(rows: Vec<super::super::tree::ProjectedMessage>) -> Vec<Message> {
    rows.into_iter()
        .map(|row| row.message)
        .filter(|message| !matches!(message, Message::System(_)))
        .collect()
}

/// A session in `root` for workspace `cwd` that Rho's loop ran through
/// `answered` at revision 5, its first compaction behind it, then handed
/// off to Claude Code from a summary.
fn handed_off_to_claude(
    root: &std::path::Path,
    cwd: &std::path::Path,
    answered: &[Message],
) -> Session {
    let session = Session::create_in_root(root, cwd).unwrap();
    session
        .save_snapshot(&snapshot(&session, 5, answered, compacted(1)), answered)
        .unwrap();
    session
        .save_handoff_for_tests(
            &snapshot(&session, 6, &[Message::user_text("summary")], compacted(2)),
            ContextHandoff::new(rho_on("outgoing"), claude()).with_summary("summary"),
            HandoffAgent::Runtimes,
        )
        .unwrap();
    session
}

// Covers: an agent's save after a handoff keeps what the session's newest
// node recorded, such as what the sessions it starts open with, which
// reads only that node.
// Kills: an agent save that writes no metadata, so a reopen reads every
// such choice as never made.
// Owner: session engine change.
#[test]
fn an_agents_saves_keep_what_the_session_records() {
    let (root, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let answered = [
        Message::user_text("do the task"),
        Message::assistant_text("done"),
    ];
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    session
        .save_snapshot(&snapshot(&session, 5, &answered, compacted(1)), &answered)
        .unwrap();
    session
        .save_handoff_for_tests(
            &snapshot(&session, 6, &[Message::user_text("summary")], compacted(2))
                .with_metadata("kept", "chosen"),
            ContextHandoff::new(rho_on("outgoing"), claude()).with_summary("summary"),
            HandoffAgent::Runtimes,
        )
        .unwrap();
    let mut history = session.handed_off().unwrap().unwrap().history;
    let reply = Message::assistant_text("went on");
    history.push(reply.clone());
    session
        .save_engine_history(
            &history,
            &[reply],
            /*first_key*/ None,
            ModelIdentity::new("claude-cli", "claude-cli", "default"),
            Vec::new(),
        )
        .unwrap();
    let id = session.id().to_owned();
    drop(session);

    let (reopened, _) = Session::open_by_id_in_root(root.path(), cwd.path(), &id).unwrap();
    assert_eq!(
        reopened.session_metadata("kept").unwrap().as_deref(),
        Some("chosen")
    );
}

// Covers: what runs a session's turns follows its latest handoff: the
// header's engine with none, Rho's loop after one back to it, and after one
// from Rho's loop the agent it moved to, with its artifacts in the
// session's folder, in plan mode. No engine this rho knows runs a session
// any other handoff moved to an agent: one saved before sessions had
// folders (it has none of its own to keep the agent's files in), one an
// agent created, whose folder holds the conversation the agent would
// resume, one moved from one agent to another, or one handed to a runtime
// this rho does not know.
// Owner: session engine change.
#[test]
fn a_handoff_to_an_agent_moves_the_engine_to_it() {
    let home = std::path::Path::new("/home/me/.rho");
    let folder = home.join("sessions/w/2026-12-08_abc/session.jsonl");
    let flat = home.join("sessions/w/2026-12-08_abc.jsonl");
    let created_on_agent = SessionEngine::AcpSession {
        artifacts: RunArtifacts::try_from(std::path::PathBuf::from("sessions/w/kept")).unwrap(),
        permission_mode: rho_protocol::PermissionMode::Bypass,
    };
    let antigravity = HandoffSide::new(AgentRuntime::Antigravity, None);
    let to = |from: HandoffSide, to: HandoffSide| Some(ContextHandoff::new(from, to));
    let cases = [
        (
            "no handoff keeps the header's",
            &folder,
            Some(created_on_agent.clone()),
            None,
            Some(created_on_agent.clone()),
        ),
        (
            "back to Rho runs Rho's loop",
            &folder,
            Some(created_on_agent.clone()),
            to(claude(), rho_on("back")),
            None,
        ),
        (
            "from Rho's loop runs the agent from the folder",
            &folder,
            None,
            to(rho_on("outgoing"), antigravity.clone()),
            Some(SessionEngine::AcpSession {
                artifacts: RunArtifacts::try_from(std::path::PathBuf::from(
                    "sessions/w/2026-12-08_abc/agent",
                ))
                .unwrap(),
                permission_mode: rho_protocol::PermissionMode::Plan,
            }),
        ),
        (
            "of one an agent created runs nothing",
            &folder,
            Some(created_on_agent.clone()),
            to(rho_on("outgoing"), claude()),
            Some(SessionEngine::Unknown),
        ),
        (
            "of a flat file runs nothing",
            &flat,
            None,
            to(rho_on("outgoing"), claude()),
            Some(SessionEngine::Unknown),
        ),
        (
            "from one agent to another runs nothing",
            &folder,
            Some(created_on_agent.clone()),
            to(claude(), antigravity),
            Some(SessionEngine::Unknown),
        ),
        (
            "to an unknown runtime runs nothing",
            &folder,
            None,
            to(
                rho_on("outgoing"),
                HandoffSide::new(AgentRuntime::Unknown, None),
            ),
            Some(SessionEngine::Unknown),
        ),
    ];

    for (name, path, header, latest, expected) in cases {
        assert_eq!(
            engine_after(path, header, latest.as_ref(), home).unwrap(),
            expected,
            "{name}"
        );
    }
}

// Covers: an agent's turns saved after a handoff moved a session Rho's loop
// ran to it reopen with the session, each a plain save after the handoff:
// they advance the revision Rho's loop left and keep its compaction state.
// Kills: an engine save that numbers its revision by its history's length
// (the file does not reopen) or resets the compaction state (each save
// becomes a compaction).
// Owner: session engine change.
#[test]
fn an_agents_turns_after_a_handoff_reopen_with_the_session() {
    let (root, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let answered = [
        Message::user_text("do the task"),
        Message::assistant_text("done"),
    ];
    let session = handed_off_to_claude(root.path(), cwd.path(), &answered);
    let agent = || ModelIdentity::new("claude-cli", "claude-cli", "default");
    // As the reopened session saves them: on the summary the handoff left.
    let handed_off = session.handed_off().unwrap().unwrap();
    let mut history = handed_off.history;
    let mut shown = conversation(handed_off.earlier);
    for message in [
        Message::user_text("go on"),
        Message::assistant_text("went on"),
    ] {
        history.push(message.clone());
        shown.push(message.clone());
        session
            .save_engine_history(
                &history,
                &[message],
                /*first_key*/ None,
                agent(),
                Vec::new(),
            )
            .unwrap();
    }
    let id = session.id().to_owned();
    drop(session);

    let (reopened, _) = Session::open_by_id_in_root(root.path(), cwd.path(), &id).unwrap();
    let kinds = reopened
        .with_session_tree(|tree| {
            Ok(tree
                .active_path()?
                .into_iter()
                .map(|node| node.kind())
                .collect::<Vec<_>>())
        })
        .unwrap();
    assert_eq!(
        (
            conversation(reopened.active_display_history().unwrap()),
            kinds
        ),
        (
            shown,
            vec![
                SessionNodeKind::Commit,
                SessionNodeKind::Compaction,
                SessionNodeKind::Commit,
                SessionNodeKind::Commit,
            ]
        )
    );
}

// Covers: a session a handoff moved to an agent shows, from before the
// handoff, the rows along the active branch through it, not the turns the
// agent ran after it, which its own journal shows.
// Owner: session engine change.
#[test]
fn the_rows_through_a_handoff_leave_out_the_agents_turns() {
    let (root, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let answered = [
        Message::user_text("do the task"),
        Message::assistant_text("done"),
    ];
    let session = handed_off_to_claude(root.path(), cwd.path(), &answered);
    let prompt = Message::user_text("go on");
    let mut history = answered.to_vec();
    history.push(prompt.clone());
    session
        .save_engine_history(
            &history,
            &[prompt],
            /*first_key*/ None,
            ModelIdentity::new("claude-cli", "claude-cli", "default"),
            Vec::new(),
        )
        .unwrap();

    let handed_off = session.handed_off().unwrap().unwrap();
    assert_eq!(
        (handed_off.agent, conversation(handed_off.earlier)),
        ("claude-cli".to_owned(), answered.to_vec())
    );
}
