use pretty_assertions::assert_eq;
use rho_sdk::model::{Message, ModelIdentity};

use super::{AcpRuntime, SessionEngine};
use crate::session::{agent_identity, Session, SessionOrigin, SessionProvenance, SessionTarget};

// Covers: an external run's session file names its engine in its header,
// and holds the run's prompt and final reply as a Rho conversation, which
// every reader of session files, listings, search and `sessions read`,
// reads as it reads any session's.
// Owner: session persistence (engine).
#[test]
fn an_engine_sessions_file_keeps_its_engine_and_its_one_turn() {
    let sessions = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let engine = SessionEngine::Acp {
        runtime: AcpRuntime::Antigravity,
        run: "run-1".into(),
        permission_mode: rho_protocol::PermissionMode::Bypass,
    };
    let provenance = SessionProvenance {
        origin: SessionOrigin::Subagent,
        parent: Some(SessionTarget::new("parent", workspace.path())),
        started_by: None,
    };
    let id = rho_sdk::SessionId::new().to_string();
    let session = Session::create_on_engine_in_root(
        sessions.path(),
        workspace.path(),
        &id,
        ("worker", "fingerprint"),
        provenance,
        &engine,
    )
    .unwrap();
    session
        .save_engine_turn(
            "Run the tests.",
            Some("All 12 passed."),
            ModelIdentity::new("antigravity", "acp", "default"),
        )
        .unwrap();
    let path = session.path().to_path_buf();
    drop(session);

    let (_, history) = Session::open_by_id_in_root(sessions.path(), workspace.path(), &id).unwrap();
    assert_eq!(
        (agent_identity::read_engine(&path).unwrap(), history),
        (
            Some(engine),
            vec![
                Message::user_text("Run the tests."),
                Message::assistant_text("All 12 passed."),
            ]
        )
    );
}

// Covers: an engine or runtime a later Rho records reads as unknown, so
// the header, and with it the session, still reads.
// Owner: session persistence (engine).
#[test]
fn a_later_engine_reads_as_unknown() {
    let read = |json: &str| serde_json::from_str::<SessionEngine>(json).unwrap();
    assert_eq!(
        [
            read(r#"{"kind":"wasm","module":"x"}"#),
            read(r#"{"kind":"acp","runtime":"gemini-cli","run":"r","permission_mode":"bypass"}"#),
        ],
        [
            SessionEngine::Unknown,
            SessionEngine::Acp {
                runtime: AcpRuntime::Unknown,
                run: "r".into(),
                permission_mode: rho_protocol::PermissionMode::Bypass,
            },
        ]
    );
}
