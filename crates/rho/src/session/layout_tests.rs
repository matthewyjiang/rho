use std::{collections::HashSet, fs, path::Path};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{ensure_session_dir, ids_on_disk, set_private_file_permissions};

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

// Covers: every list, lookup and save makes sure of these modes, and setting
// one that is right already waits for the file system's journal. One that is
// too open is still tightened.
// Owner: session store layout.
#[cfg(unix)]
#[test]
fn a_mode_is_set_only_when_it_is_another() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let home = TempDir::new().unwrap();
    let root = home.path().join("sessions");
    let make_private = || {
        let dir = ensure_session_dir(&root, Path::new("/work")).unwrap();
        let path = dir.join("session.jsonl");
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        set_private_file_permissions(&file).unwrap();
        [root.clone(), dir, path]
    };
    let paths = make_private();
    let modes = || {
        paths
            .each_ref()
            .map(|path| fs::metadata(path).unwrap().permissions().mode() & 0o7777)
    };
    // Setting a mode moves this time, and opening a file to append does not.
    let changed_at = |path: &Path| {
        let metadata = fs::metadata(path).unwrap();
        (metadata.ctime(), metadata.ctime_nsec())
    };
    let before = paths.each_ref().map(|path| changed_at(path));
    let clock = tempfile::NamedTempFile::new_in(home.path()).unwrap();
    while changed_at(clock.path()) <= *before.iter().max().unwrap() {
        clock
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))
            .unwrap();
    }

    make_private();
    let after = paths.each_ref().map(|path| changed_at(path));
    for path in &paths {
        fs::set_permissions(path, fs::Permissions::from_mode(0o1755)).unwrap();
    }
    make_private();

    assert_eq!(after, before);
    assert_eq!(modes(), [0o700, 0o700, 0o600]);
}
