use pretty_assertions::assert_eq;

use super::*;

// Covers: a file someone else saved since it was read is never replaced.
// Owner: config writer
#[test]
fn only_a_file_that_still_holds_what_was_read_is_replaced() {
    struct Case {
        name: &'static str,
        read: Option<&'static str>,
        now: Option<&'static str>,
        replacement: Replacement,
        left: Option<&'static str>,
    }
    let cases = [
        Case {
            name: "unchanged",
            read: Some("old"),
            now: Some("old"),
            replacement: Replacement::Done,
            left: Some("new"),
        },
        Case {
            name: "edited to the same length",
            read: Some("old"),
            now: Some("own"),
            replacement: Replacement::Changed,
            left: Some("own"),
        },
        Case {
            name: "deleted",
            read: Some("old"),
            now: None,
            replacement: Replacement::Changed,
            left: None,
        },
        Case {
            name: "still missing",
            read: None,
            now: None,
            replacement: Replacement::Done,
            left: Some("new"),
        },
        Case {
            name: "created",
            read: None,
            now: Some("own"),
            replacement: Replacement::Changed,
            left: Some("own"),
        },
    ];
    for case in cases {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        if let Some(now) = case.now {
            fs::write(&path, now).unwrap();
        }
        let replacement = replace_unchanged(&path, case.read.map(str::as_bytes), b"new").unwrap();
        // Nothing but the file itself is left behind.
        let left = fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            (replacement, left),
            (
                case.replacement,
                case.left.map(str::to_owned).into_iter().collect()
            ),
            "{}",
            case.name
        );
    }
}

// Covers: a file kept elsewhere behind a link, as in a dotfiles folder, is
// changed there and the link stays; a replaced file is private, and one left
// alone keeps its mode.
// Owner: config writer
#[cfg(unix)]
#[test]
fn a_link_stays_and_only_a_replaced_file_becomes_private() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    for (read, replacement, left, mode) in [
        ("old", Replacement::Done, "new", 0o600),
        ("older", Replacement::Changed, "old", 0o644),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let (link, target) = (
            directory.path().join("config.toml"),
            directory.path().join("dotfiles.toml"),
        );
        fs::write(&target, "old").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        symlink("dotfiles.toml", &link).unwrap();

        let replaced = replace_unchanged(&link, Some(read.as_bytes()), b"new").unwrap();

        assert_eq!(
            (
                replaced,
                fs::read_link(&link).unwrap(),
                fs::read_to_string(&target).unwrap(),
                fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            ),
            (replacement, "dotfiles.toml".into(), left.to_owned(), mode)
        );
    }
}

// Covers: saving works while another program has the file open, as a virus
// scanner or an editor does, and an edit saved since still stays.
// Owner: config writer, Windows only
#[cfg(windows)]
#[test]
fn a_file_another_program_has_open_is_replaced() {
    use std::os::windows::fs::OpenOptionsExt;

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
    };

    let share_writes = FILE_SHARE_READ | FILE_SHARE_WRITE;
    for (access, share) in [
        (READ_CONTROL, share_writes),
        (FILE_GENERIC_READ, share_writes | FILE_SHARE_DELETE),
    ] {
        for (read, replacement, left) in [
            ("old", Replacement::Done, "new"),
            ("older", Replacement::Changed, "old"),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("config.toml");
            fs::write(&path, "old").unwrap();
            let held = fs::OpenOptions::new()
                .access_mode(access)
                .share_mode(share)
                .open(&path)
                .unwrap();

            let replaced = replace_unchanged(&path, Some(read.as_bytes()), b"new").unwrap();

            drop(held);
            assert_eq!(
                (replaced, fs::read_to_string(&path).unwrap()),
                (replacement, left.to_owned()),
                "access {access:#x}, read {read:?}"
            );
        }
    }
}
