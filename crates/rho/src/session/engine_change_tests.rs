use std::fs;

use pretty_assertions::assert_eq;
use rho_protocol::{AgentRuntime as WireRuntime, ContextHandoff, HandoffSide, ModelRef};
use rho_providers::model::{Message, ModelIdentity};
use rho_sdk::{CompactionState, Revision, SessionId, SessionSnapshot};

use super::super::{persistence::SessionEntry, tree::SessionTree, Session};
use crate::agent::AgentRuntime;

fn rho_on(model: &str) -> HandoffSide {
    HandoffSide::new(
        WireRuntime::Rho,
        Some(ModelRef {
            provider: "test".into(),
            model: model.into(),
        }),
    )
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

/// What a reopen of a session finds.
#[derive(Debug, PartialEq)]
struct Reopened {
    version: u32,
    handed_off_to: Option<HandoffSide>,
    /// The runtimes it may run its turns on.
    runs_on: Vec<AgentRuntime>,
    /// The conversation's rows.
    shown: Vec<Message>,
}

// Covers: the latest handoff names what runs a session's turns, and a
// reopen finds it; one that moves them to another runtime raises the
// header to version 6 first, which older releases refuse, also for a
// version 4 file, whose rows still read, while one that keeps the runtime
// leaves the header, which older releases read as a compaction. Saves after
// the rewrite append as before.
// Owner: session engine change.
#[test]
fn a_handoff_to_another_runtime_raises_the_header_and_names_the_runtime() {
    struct Case {
        name: &'static str,
        created_version: u32,
        to: HandoffSide,
        expected: Reopened,
    }
    let shown = vec![
        Message::user_text("do the task"),
        Message::assistant_text("done"),
        Message::assistant_text("next"),
    ];
    let claude = HandoffSide::new(WireRuntime::ClaudeCli, None);
    let cases = [
        Case {
            name: "another model keeps the header",
            created_version: 5,
            to: rho_on("incoming"),
            expected: Reopened {
                version: 5,
                handed_off_to: Some(rho_on("incoming")),
                runs_on: vec![AgentRuntime::Rho],
                shown: shown.clone(),
            },
        },
        Case {
            name: "another runtime raises the header",
            created_version: 5,
            to: claude.clone(),
            expected: Reopened {
                version: 6,
                handed_off_to: Some(claude.clone()),
                runs_on: vec![AgentRuntime::ClaudeCli],
                shown: shown.clone(),
            },
        },
        Case {
            name: "a version 4 file raised keeps its rows",
            created_version: 4,
            to: claude.clone(),
            expected: Reopened {
                version: 6,
                handed_off_to: Some(claude.clone()),
                runs_on: vec![AgentRuntime::ClaudeCli],
                shown: shown.clone(),
            },
        },
    ];

    for case in cases {
        let (root, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
        let mut created = header(&session);
        let SessionEntry::Session { version, .. } = &mut created else {
            panic!("the file starts with its header");
        };
        *version = case.created_version;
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
        let compacted = CompactionState::from_parts(1, 1, Some(Revision::from_u64(2)))
            .with_last_compaction_tokens(40, 10);
        let summarized = [Message::user_text("summary")];
        session
            .save_handoff_for_tests(
                &snapshot(&session, 2, &summarized, compacted.clone()),
                ContextHandoff::new(rho_on("outgoing"), case.to),
            )
            .unwrap();
        let next = [summarized[0].clone(), shown[2].clone()];
        session
            .save_snapshot(&snapshot(&session, 3, &next, compacted), &next[1..])
            .unwrap();
        let id = session.id().to_owned();
        drop(session);

        let (reopened, _) = Session::open_by_id_in_root(root.path(), cwd.path(), &id).unwrap();
        let found = Reopened {
            version: header_version(&reopened),
            handed_off_to: reopened.handed_off_to().unwrap(),
            runs_on: [
                AgentRuntime::Rho,
                AgentRuntime::ClaudeCli,
                AgentRuntime::Antigravity,
            ]
            .into_iter()
            .filter(|runtime| reopened.require_runtime(*runtime).is_ok())
            .collect(),
            shown: reopened
                .active_display_history()
                .unwrap()
                .into_iter()
                .map(|row| row.message)
                // The handoff's own row, which the tree draws.
                .filter(|message| !matches!(message, Message::System(_)))
                .collect(),
        };
        assert_eq!(found, case.expected, "{}", case.name);
    }
}
