use std::{fs, path::PathBuf};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::matching_session_files;

// Covers: a lookup skips entries by their name, and one it skips wrongly is a
// session nobody can open. Each kind of entry that is a session is found by
// its whole id and by a prefix, and what is none stays out.
// Owner: session store lookup.
#[test]
fn every_kind_of_session_is_found_by_its_name() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join("workspace_top-id");
    for folder in ["12_folder-id", "13_dotted-id.jsonl", "no-time_named-id"] {
        fs::create_dir_all(dir.join(folder)).unwrap();
        fs::write(dir.join(folder).join("session.jsonl"), "").unwrap();
    }
    fs::write(dir.join("34_legacy-id.jsonl"), "").unwrap();
    fs::write(dir.join("session.jsonl"), "").unwrap();
    for left_over in ["12_folder-id.web", "56_left-id"] {
        fs::create_dir(dir.join(left_over)).unwrap();
    }
    fs::write(dir.join("78_note-id.txt"), "").unwrap();

    let sessions = [
        ("folder-id", "12_folder-id/session.jsonl"),
        ("dotted-id.jsonl", "13_dotted-id.jsonl/session.jsonl"),
        ("named-id", "no-time_named-id/session.jsonl"),
        ("legacy-id", "34_legacy-id.jsonl"),
        ("top-id", "session.jsonl"),
    ];
    for (id, transcript) in sessions {
        for wanted in [id, &id[..3]] {
            let found = matching_session_files(&dir, wanted).unwrap();
            assert_eq!(found, [dir.join(transcript)], "{wanted}");
        }
    }
    for no_session in ["left-id", "note-id", "legacy-id.jsonl", "older-id"] {
        let found = matching_session_files(&dir, no_session).unwrap();
        assert_eq!(found, Vec::<PathBuf>::new(), "{no_session}");
    }
}
