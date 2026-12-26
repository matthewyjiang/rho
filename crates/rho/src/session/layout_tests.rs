use std::{collections::HashSet, fs};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{ids_on_disk, SessionUnit, SESSION_TRANSCRIPT_FILE_NAME};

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

// Covers: a list reads a workspace's directory entry by entry, and must find
// the same sessions, with the same size, as a look at each path does, whatever
// the entry is: a link, a folder without a transcript, a file of another kind.
// Owner: session layout
#[cfg(unix)]
#[test]
fn an_entry_is_the_unit_its_path_is() {
    use std::os::unix::fs::symlink;

    let elsewhere = tempfile::tempdir().unwrap();
    let linked = elsewhere.path().join("5_linked");
    fs::create_dir(&linked).unwrap();
    fs::write(linked.join(SESSION_TRANSCRIPT_FILE_NAME), "linked").unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let at = |name: &str| workspace.path().join(name);
    for folder in ["1_folder", "2_empty", "3_odd", "4_named.jsonl"] {
        fs::create_dir(at(folder)).unwrap();
    }
    fs::write(at("1_folder").join(SESSION_TRANSCRIPT_FILE_NAME), "one").unwrap();
    fs::create_dir(at("3_odd").join(SESSION_TRANSCRIPT_FILE_NAME)).unwrap();
    fs::write(at("6_flat.jsonl"), "flat one").unwrap();
    fs::write(at("notes.txt"), "no session").unwrap();
    symlink(&linked, at("5_linked")).unwrap();
    symlink(
        linked.join(SESSION_TRANSCRIPT_FILE_NAME),
        at("7_link.jsonl"),
    )
    .unwrap();
    symlink(at("nowhere"), at("8_broken.jsonl")).unwrap();

    let mut found = Vec::new();
    for entry in fs::read_dir(workspace.path()).unwrap() {
        let entry = entry.unwrap();
        let by_entry = SessionUnit::from_entry(&entry)
            .map(|(unit, looked)| (unit, looked.map(|metadata| metadata.len())));
        let by_path = SessionUnit::from_path(&entry.path()).map(|unit| {
            let size = fs::metadata(unit.transcript_path()).ok();
            (unit, size.map(|metadata| metadata.len()))
        });
        assert_eq!(by_entry, by_path, "{:?}", entry.file_name());
        if let Some((_, size)) = by_entry {
            found.push((entry.file_name().into_string().unwrap(), size));
        }
    }
    found.sort();
    let expected = [
        ("1_folder", Some(3)),
        ("5_linked", Some(6)),
        ("6_flat.jsonl", Some(8)),
        ("7_link.jsonl", Some(6)),
        ("8_broken.jsonl", None),
    ];
    assert_eq!(found, expected.map(|(name, size)| (name.to_owned(), size)));
}
