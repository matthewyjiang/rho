use std::sync::Barrier;

use pretty_assertions::assert_eq;
use rho_protocol::methods::HostPath;

use super::*;
use crate::app::daemon_host::machine_test_support::host;

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Over a file the client read as `bytes`.
fn over(bytes: &[u8]) -> FsWriteOver {
    FsWriteOver::File {
        sha256: sha256(bytes),
    }
}

fn save(folder: &Path, path: &str, text: &str, over: FsWriteOver) -> Result<FsWrite, RpcError> {
    write(FsWriteParams::new(
        host(folder),
        HostPath::new(path),
        text,
        over,
    ))
}

/// The answer for the file at `path` as it is now.
fn written_as(path: &Path) -> FsWrite {
    written(&fs::metadata(path).unwrap())
}

/// The names in `folder`, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

// Covers: a save lands only over what the client says is there, byte for
// byte; one sent again succeeds; a stale one, and one of a new file where
// something is, leave what is there; and none leaves a temp file.
// Owner: daemon host calls.
#[test]
fn a_save_lands_only_over_what_its_client_saw() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path();
    let file = folder.join("a.txt");
    fs::write(&file, "old").unwrap();
    fs::create_dir(folder.join("sub")).unwrap();
    let new = "\u{feff}new\r\nno final newline";

    let saved = save(folder, "a.txt", new, over(b"old")).unwrap();
    assert_eq!(saved, written_as(&file));
    let again = save(folder, "a.txt", new, over(b"old")).unwrap();
    assert_eq!(again, saved);

    let refused = [
        ("a.txt", over(b"old"), FsWrite::Changed),
        ("a.txt", FsWriteOver::Nothing, FsWrite::Changed),
        ("sub", FsWriteOver::Nothing, FsWrite::Changed),
        ("sub", over(b""), FsWrite::Gone),
        ("missing.txt", over(b""), FsWrite::Gone),
    ];
    for (path, over, answer) in refused {
        let saved = save(folder, path, "stale", over.clone()).unwrap();
        assert_eq!(saved, answer, "{path} over {over:?}");
    }
    assert_eq!(fs::read(&file).unwrap(), new.as_bytes());

    let made = save(folder, "x/y/new.txt", "made", FsWriteOver::Nothing).unwrap();
    assert_eq!(made, written_as(&folder.join("x/y/new.txt")));
    let gone = folder.join("gone");
    save(&gone, "new.txt", "made", FsWriteOver::Nothing).unwrap_err();
    assert_eq!(names(folder), ["a.txt", "sub", "x"]);
    assert_eq!(names(&folder.join("x/y")), ["new.txt"]);
}

// Covers: of saves that race over the same file, or to make it, at most one
// is told it was written, and the file holds that one's text. A second
// `written` would be a text lost without a word.
// Owner: daemon host calls.
#[test]
fn racing_saves_never_lose_one_that_was_written() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    for first in [Some("old"), None] {
        let over = match first {
            Some(text) => {
                fs::write(&file, text).unwrap();
                over(text.as_bytes())
            }
            None => {
                fs::remove_file(&file).unwrap();
                FsWriteOver::Nothing
            }
        };
        let texts = ["one", "two", "three", "four"];
        let start = Barrier::new(texts.len());
        let written: Vec<&str> = std::thread::scope(|scope| {
            let saves = texts.map(|text| {
                let (over, start, folder) = (over.clone(), &start, dir.path());
                scope.spawn(move || {
                    start.wait();
                    save(folder, "a.txt", text, over)
                })
            });
            // A save may also be refused, when the disk keeps the lock busy.
            std::iter::zip(texts, saves)
                .filter_map(|(text, save)| {
                    matches!(save.join().unwrap(), Ok(FsWrite::Written { .. })).then_some(text)
                })
                .collect()
        });
        assert_eq!(written, [fs::read_to_string(&file).unwrap()]);
        assert_eq!(names(dir.path()), ["a.txt"]);
    }
}

// Covers: a save waits for an agent's rewrite under way, and is refused
// rather than written over a file that is only half there.
// Owner: daemon host calls, with rho-tools' file lock.
#[test]
fn a_save_never_lands_during_an_agents_rewrite() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, "half").unwrap();
    let rewrite = lock_for_rewrite(&file, "a.txt", "").unwrap();

    let refused = save(dir.path(), "a.txt", "mine", over(b"half")).unwrap_err();
    drop(rewrite);

    assert_eq!(refused.code, ErrorCode::HostCallFailed.code());
    assert_eq!(fs::read_to_string(&file).unwrap(), "half");
}

// Covers: a file deleted just after a save's first look makes the save look
// again, which answers `gone`, instead of failing it.
// Owner: daemon host calls.
#[test]
fn a_file_deleted_during_a_save_is_looked_for_again() {
    let dir = tempfile::tempdir().unwrap();
    let write = Write {
        folder: dir.path(),
        path: dir.path().join("a.txt"),
        text: b"mine",
        expected: Some(sha256(b"old")),
    };

    let tried = write.replace_if_there().unwrap();

    assert!(matches!(tried, Tried::Moved));
    assert_eq!(names(dir.path()), [""; 0]);
}

/// A group the test's user is in besides the one its files get, if any.
#[cfg(unix)]
fn another_group(files_group: u32) -> Option<u32> {
    // SAFETY: a count of 0 asks how many groups there are and writes none.
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    let mut groups = vec![0; usize::try_from(count).unwrap()];
    // SAFETY: `groups` has room for the `count` ids it may write.
    assert_ne!(unsafe { libc::getgroups(count, groups.as_mut_ptr()) }, -1);
    groups.into_iter().find(|&group| group != files_group)
}

// Covers: a save keeps a file's group, where the test's user is in a second
// one, and its mode, the set-group-ID bit that a change of group clears
// included; keeps a link a link, and makes the missing file one leads to;
// and it takes a name as long as the filesystem does.
// Owner: daemon host calls on Unix.
#[cfg(unix)]
#[test]
fn groups_modes_links_and_long_names_survive_a_save() {
    use std::os::unix::fs::{chown, symlink, MetadataExt as _, PermissionsExt as _};

    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path();
    let long = "n".repeat(255);
    let file = folder.join(&long);
    fs::write(&file, "old").unwrap();
    if let Some(group) = another_group(fs::metadata(&file).unwrap().gid()) {
        chown(&file, /*uid*/ None, Some(group)).unwrap();
    }
    fs::set_permissions(&file, fs::Permissions::from_mode(0o2751)).unwrap();
    let access = |path: &Path| {
        let metadata = fs::metadata(path).unwrap();
        (metadata.uid(), metadata.gid(), metadata.mode())
    };
    let before = access(&file);
    symlink(&long, folder.join("link")).unwrap();
    symlink("made", folder.join("dangling")).unwrap();

    save(folder, "link", "new", over(b"old")).unwrap();
    save(folder, "dangling", "made", FsWriteOver::Nothing).unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "new");
    assert_eq!(access(&file), before);
    assert_eq!(fs::read_to_string(folder.join("made")).unwrap(), "made");
    assert!(folder.join("link").is_symlink());
    assert!(folder.join("dangling").is_symlink());
    assert_eq!(names(folder), ["dangling", "link", "made", &long]);
}

// Covers: a save that fails leaves the old text, no temp file and none of
// the folders it made, also when only the last step, the rename, fails.
// Owner: daemon host calls on Unix.
#[cfg(unix)]
#[test]
fn a_failed_save_leaves_everything_as_it_was() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path();
    let file = folder.join("read-only.txt");
    fs::write(&file, "old").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();

    save(folder, "read-only.txt", "new", over(b"old")).unwrap_err();
    // Nothing is there, and no file can take a name that ends in a slash.
    save(folder, "x/y/new.txt/", "new", FsWriteOver::Nothing).unwrap_err();

    assert_eq!(fs::read_to_string(&file).unwrap(), "old");
    assert_eq!(names(folder), ["read-only.txt"]);
}

// Covers: a new file whose name Windows trims is made by the trimmed name,
// so reading it, or sending the save again, finds it.
// Owner: daemon host calls on Windows.
#[cfg(windows)]
#[test]
fn a_name_windows_trims_is_found_again() {
    let dir = tempfile::tempdir().unwrap();

    let saved = save(dir.path(), "notes.", "text", FsWriteOver::Nothing).unwrap();
    let again = save(dir.path(), "notes.", "text", FsWriteOver::Nothing).unwrap();

    assert_eq!(names(dir.path()), ["notes"]);
    assert_eq!(saved, written_as(&dir.path().join("notes")));
    assert_eq!(again, saved);
}
