use std::fs;

use pretty_assertions::assert_eq;
use rho_providers::model::Message;

use super::*;

// Covers: an export handle must not prevent the next checkpoint from saving
// (Windows file sharing), even when the exporter then rejects the new data.
// Owner: saved session transcript reader.
#[test]
fn checkpoint_can_append_while_the_export_file_is_open() {
    let temporary = tempfile::tempdir().unwrap();
    let home = temporary.path().canonicalize().unwrap();
    let root = session_root_in(&home);
    let session = Session::create_in_root(&root, &home).unwrap();
    session
        .append_message(&Message::user_text("first"))
        .unwrap();
    let dir = session_dir_in_root(&root, &home);
    let (open, _) = open_exact(&dir, session.path(), session.id()).unwrap();
    let before = open.metadata().unwrap().len();
    session.append_message(&Message::user_text("next")).unwrap();
    assert!(open.metadata().unwrap().len() > before);
}

// Covers: each model reference inherits the node timestamp by copying it.
// Corrupt storage must fail before an oversized timestamp fans out.
// Owner: saved session transcript reader.
#[test]
fn download_refuses_oversized_timestamps_before_they_are_copied() {
    let temporary = tempfile::tempdir().unwrap();
    let home = temporary.path().canonicalize().unwrap();
    let root = session_root_in(&home);
    let session = Session::create_in_root(&root, &home).unwrap();
    session
        .append_message(&Message::user_text("hello"))
        .unwrap();
    let workspace = SessionWorkspaceDigest::of(home.to_str().unwrap());
    let read = || Session::saved_transcript(&home, session.id(), workspace, || false);
    read().unwrap();
    let file = fs::read_to_string(session.path()).unwrap();
    let (header, node) = file.split_once('\n').unwrap();
    let mut node: serde_json::Value = serde_json::from_str(node).unwrap();
    let original = node.clone();
    node["timestamp"] = serde_json::json!("9".repeat(4096));
    node["display_messages"] = serde_json::json!(vec![serde_json::json!({"model": 0}); 128]);
    let mut inline = original;
    inline["display_messages"] = serde_json::json!([{
        "timestamp": "9".repeat(4096),
        "message": Message::user_text("hello"),
    }]);
    for node in [node, inline] {
        fs::write(session.path(), format!("{header}\n{node}\n")).unwrap();
        assert_eq!(
            read().unwrap_err(),
            SnapshotError::Failed(TranscriptFailure::Unavailable)
        );
    }
}

// Covers: foreground writes and daemon search can open one index under
// different spellings. The selected connection cannot decide which rows work.
// Owner: saved transcript binding.
#[cfg(unix)]
#[test]
fn cached_home_aliases_bind_to_the_same_saved_transcripts() {
    let temporary = tempfile::tempdir().unwrap();
    let base = temporary.path().canonicalize().unwrap();
    let home = base.join("real");
    fs::create_dir(&home).unwrap();
    let sessions = ["first", "second"].map(|name| {
        let alias = base.join(name);
        std::os::unix::fs::symlink(&home, &alias).unwrap();
        let session = Session::create_in_root(&session_root_in(&alias), &home).unwrap();
        session.append_message(&Message::user_text(name)).unwrap();
        session
    });
    index::open_index(&session_root_in(&home)).unwrap();
    let workspace = SessionWorkspaceDigest::of(home.to_str().unwrap());
    for session in sessions {
        let export = Session::saved_transcript(&home, session.id(), workspace, || false).unwrap();
        assert_eq!(export.id, session.id());
    }
}

// Covers: two copies under the same workspace collapse into one index row.
// Owner: saved transcript binding.
#[test]
fn duplicate_saved_units_are_not_disambiguated_by_the_index() {
    let temporary = tempfile::tempdir().unwrap();
    let home = temporary.path().canonicalize().unwrap();
    let root = session_root_in(&home);
    let session = Session::create_in_root(&root, &home).unwrap();
    session
        .append_message(&Message::user_text("first"))
        .unwrap();
    let older = fs::read(session.path()).unwrap();
    session
        .append_message(&Message::user_text("latest"))
        .unwrap();
    let workspace = SessionWorkspaceDigest::of(home.to_str().unwrap());
    let read = || Session::saved_transcript(&home, session.id(), workspace, || false);
    read().unwrap();
    for name in [
        format!("1_{}", session.id()),
        format!("1_backup_{}", session.id()),
    ] {
        let copy = session_dir_in_root(&root, &home).join(name);
        let legacy = copy.with_extension("jsonl");
        fs::write(&legacy, &older).unwrap();
        assert_eq!(read().unwrap_err(), SnapshotError::Missing);
        fs::remove_file(legacy).unwrap();
        fs::create_dir(&copy).unwrap();
        fs::write(copy.join(SESSION_TRANSCRIPT_FILE_NAME), &older).unwrap();
        assert_eq!(read().unwrap_err(), SnapshotError::Missing);
        fs::remove_dir_all(copy).unwrap();
    }
}
