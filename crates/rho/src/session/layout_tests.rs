use std::{collections::HashSet, fs};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::ids_on_disk;

// Covers: the daemon takes each session this leaves out for deleted, so it
// names one whose transcript cannot be read, in either layout, and fails
// when the sessions folder is missing or holds nothing but a new index, as
// one not mounted does. What a delete cut short leaves is no session.
// Owner: session store layout.
#[test]
fn only_a_session_with_no_file_left_is_gone() {
    let home = TempDir::new().unwrap();
    let root = home.path().join("sessions");
    let missing = ids_on_disk(&root);
    fs::create_dir(&root).unwrap();
    fs::write(root.join("index.sqlite3"), "").unwrap();
    let only_an_index = ids_on_disk(&root);
    let workspace = root.join("workspace");
    for (unit, file) in [
        ("12_folder-id", "session.jsonl"),
        ("56_left-over", "seen-files.jsonl"),
    ] {
        fs::create_dir_all(workspace.join(unit)).unwrap();
        fs::write(workspace.join(unit).join(file), "not a header").unwrap();
    }
    fs::write(workspace.join("34_legacy-id.jsonl"), "not a header").unwrap();

    let found = ids_on_disk(&root).unwrap();

    assert!(missing.is_err() && only_an_index.is_err());
    let expected = ["folder-id", "legacy-id"].map(str::to_owned);
    assert_eq!(found, HashSet::from(expected));
}
