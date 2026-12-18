use std::fs;

use pretty_assertions::assert_eq;
use rho_providers::model::Message;

use super::*;

// Covers: an export handle must not prevent the next checkpoint from saving
// (Windows file sharing), even when the exporter then rejects the new data.
// Owner: saved session transcript reader.
#[test]
fn checkpoint_can_append_while_the_export_file_is_open() {
    let home = tempfile::tempdir().unwrap();
    let root = session_root_in(home.path());
    let session = Session::create_in_root(&root, home.path()).unwrap();
    session
        .append_message(&Message::user_text("first"))
        .unwrap();
    let dir = session_dir_in_root(&root, home.path());
    let (open, _) = open_exact(&dir, session.path(), session.id()).unwrap();
    let before = open.metadata().unwrap().len();
    session.append_message(&Message::user_text("next")).unwrap();
    assert!(open.metadata().unwrap().len() > before);
}

// Covers: each model reference inherits the node timestamp by copying it.
// Corrupt storage must fail before an oversized timestamp fans out.
// Owner: saved session transcript reader.
#[test]
fn download_refuses_an_oversized_inherited_timestamp() {
    let home = tempfile::tempdir().unwrap();
    let root = session_root_in(home.path());
    let session = Session::create_in_root(&root, home.path()).unwrap();
    session
        .append_message(&Message::user_text("hello"))
        .unwrap();
    let workspace = SessionWorkspaceDigest::of(home.path().to_str().unwrap());
    let read = || Session::saved_transcript(home.path(), session.id(), workspace, || false);
    read().unwrap();
    let file = fs::read_to_string(session.path()).unwrap();
    let (header, node) = file.split_once('\n').unwrap();
    let mut node: serde_json::Value = serde_json::from_str(node).unwrap();
    node["timestamp"] = serde_json::json!("9".repeat(4096));
    node["display_messages"] = serde_json::json!(vec![serde_json::json!({"model": 0}); 128]);
    fs::write(session.path(), format!("{header}\n{node}\n")).unwrap();
    assert_eq!(
        read().unwrap_err(),
        RpcError::from(TranscriptFailure::Unavailable)
    );
}
