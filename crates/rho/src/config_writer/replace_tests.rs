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
        let replacement = replace_if_unchanged(
            &path,
            case.read.map(str::as_bytes),
            b"new",
            ReplacedAccess::Private,
        )
        .unwrap();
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

        let replaced = replace_if_unchanged(
            &link,
            Some(read.as_bytes()),
            b"new",
            ReplacedAccess::Private,
        )
        .unwrap();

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

// Covers: for a file that must not be a link, one that takes its place after the
// writer looked is a change: it stays, and nothing is written behind it.
// Owner: config writer
#[cfg(unix)]
#[test]
fn a_link_that_takes_a_files_place_is_not_followed() {
    for text in [Some("old"), None] {
        let directory = tempfile::tempdir().unwrap();
        let (path, target) = (
            directory.path().join("AGENTS.md"),
            directory.path().join("elsewhere"),
        );
        if let Some(text) = text {
            fs::write(&target, text).unwrap();
        }
        std::os::unix::fs::symlink(&target, &path).unwrap();

        let replaced = replace_regular_if_unchanged(
            &path,
            text.map(str::as_bytes),
            b"new",
            ReplacedAccess::KeptOrUmask,
        );

        assert_eq!(
            (
                replaced.unwrap(),
                fs::read_link(&path).unwrap(),
                fs::read_to_string(&target).ok().as_deref(),
            ),
            (Replacement::Changed, target, text)
        );
    }
}

// Covers: a link that takes the file's place just before the swap goes back,
// also one that leads nowhere or to the same text.
// Owner: config writer
#[cfg(unix)]
#[test]
fn a_link_saved_just_before_the_swap_goes_back() {
    for text in [Some("old"), None] {
        let directory = tempfile::tempdir().unwrap();
        let (path, target) = (
            directory.path().join("AGENTS.md"),
            directory.path().join("elsewhere"),
        );
        fs::write(&path, "old").unwrap();
        if let Some(text) = text {
            fs::write(&target, text).unwrap();
        }
        let steps = std::cell::Cell::new(0);

        let replaced = replace_with(
            |new, path| {
                if steps.replace(steps.get() + 1) == 0 {
                    fs::remove_file(path).unwrap();
                    std::os::unix::fs::symlink(&target, path).unwrap();
                }
                displace(new, path)
            },
            &path,
            Some(b"old"),
            b"new",
            ReplacedAccess::Private,
        );

        assert_eq!(
            (
                replaced.unwrap(),
                fs::read_link(&path).unwrap(),
                fs::read_to_string(&target).ok().as_deref(),
                fs::read_dir(directory.path()).unwrap().count(),
            ),
            (
                Replacement::Changed,
                target,
                text,
                1 + usize::from(text.is_some())
            )
        );
    }
}

// Covers: when a linked file cannot be saved because of the folder it is in,
// the error names that file, and the link stays.
// Owner: config writer
#[cfg(unix)]
#[test]
fn an_error_names_the_file_behind_a_link() {
    let directory = tempfile::tempdir().unwrap();
    // No folder, for any user: nothing can be written in a file.
    let store = directory.path().join("store");
    fs::write(&store, "").unwrap();
    let (link, target) = (
        directory.path().join("config.toml"),
        store.join("mine.toml"),
    );
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let error = replace_if_unchanged(&link, None, b"new", ReplacedAccess::Private).unwrap_err();

    assert!(matches!(error, ReplaceError::Io(_)));
    assert!(
        error.to_string().contains(target.to_str().unwrap()),
        "{error}"
    );
    assert_eq!(fs::read_link(&link).unwrap(), target);
}

// Covers: a save that lands just before rho's is put back, and one that
// lands meanwhile is the one that stays; a file system that cannot swap
// still saves and still keeps a finished edit; and when an edit cannot be
// put back, the error says where it is.
// Owner: config writer
#[test]
fn someone_elses_save_survives_every_step() {
    struct Case {
        name: &'static str,
        read: &'static str,
        /// What happens instead of the plain step, by its number.
        step: fn(usize, &Path, &Path) -> Result<PathBuf, ReplaceError>,
        replacement: Option<Replacement>,
        left: &'static str,
        /// What the file named by the error holds.
        kept: Option<&'static str>,
    }
    let cannot_swap: fn(usize, &Path, &Path) -> Result<PathBuf, ReplaceError> =
        |_, _, _| Err(io::Error::from(io::ErrorKind::Unsupported).into());
    let cases = [
        Case {
            name: "saved just before the swap",
            read: "old",
            step: |step, new, path| {
                if step == 0 {
                    fs::write(path, "theirs").unwrap();
                }
                displace(new, path)
            },
            replacement: Some(Replacement::Changed),
            left: "theirs",
            kept: None,
        },
        Case {
            name: "saved again before the first save is back",
            read: "old",
            step: |step, new, path| {
                if let Some(saved) = ["theirs", "newest"].get(step) {
                    fs::write(path, saved).unwrap();
                }
                displace(new, path)
            },
            replacement: Some(Replacement::Changed),
            left: "newest",
            kept: None,
        },
        Case {
            name: "cannot be swapped back",
            read: "old",
            step: |step, new, path| {
                if step == 1 {
                    return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
                }
                fs::write(path, "theirs").unwrap();
                displace(new, path)
            },
            replacement: Some(Replacement::Changed),
            left: "theirs",
            kept: None,
        },
        Case {
            name: "cannot be put back beside a newer save",
            read: "old",
            step: |step, new, path| {
                fs::write(path, ["theirs", "newest"][step]).unwrap();
                if step == 1 {
                    return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
                }
                displace(new, path)
            },
            replacement: None,
            left: "newest",
            kept: Some("theirs"),
        },
        Case {
            name: "no swap, unchanged",
            read: "old",
            step: cannot_swap,
            replacement: Some(Replacement::Done),
            left: "new",
            kept: None,
        },
        Case {
            name: "no swap, edited",
            read: "older",
            step: cannot_swap,
            replacement: Some(Replacement::Changed),
            left: "old",
            kept: None,
        },
    ];
    for case in cases {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        fs::write(&path, "old").unwrap();
        let steps = std::cell::Cell::new(0);

        let replaced = replace_with(
            |new, path| (case.step)(steps.replace(steps.get() + 1), new, path),
            &path,
            Some(case.read.as_bytes()),
            b"new",
            ReplacedAccess::Private,
        );

        let (replacement, kept) = match replaced {
            Ok(replacement) => (Some(replacement), None),
            Err(ReplaceError::Stranded { kept, .. }) => {
                (None, Some(fs::read_to_string(kept).unwrap()))
            }
            Err(error) => panic!("{}: {error}", case.name),
        };
        assert_eq!(
            (
                replacement,
                fs::read_to_string(&path).unwrap().as_str(),
                kept.as_deref(),
                fs::read_dir(directory.path()).unwrap().count(),
            ),
            (
                case.replacement,
                case.left,
                case.kept,
                1 + usize::from(case.kept.is_some()),
            ),
            "{}",
            case.name
        );
    }
}

// Covers: saving works while another program has the file open, as a virus
// scanner or an editor does, and an edit saved meanwhile goes back in place.
// Owner: config writer, Windows only
#[cfg(windows)]
#[test]
fn a_file_another_program_has_open_is_replaced() {
    use std::os::windows::fs::OpenOptionsExt;

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
    };

    let share_writes = FILE_SHARE_READ | FILE_SHARE_WRITE;
    // What someone saves just before the swap, if anything.
    for (saved, replacement, left) in [
        (None, Replacement::Done, "new"),
        (Some("theirs"), Replacement::Changed, "theirs"),
    ] {
        for (access, share) in [
            (READ_CONTROL, share_writes),
            (FILE_GENERIC_READ, share_writes | FILE_SHARE_DELETE),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("config.toml");
            fs::write(&path, "old").unwrap();
            let held = fs::OpenOptions::new()
                .access_mode(access)
                .share_mode(share)
                .open(&path)
                .unwrap();
            let steps = std::cell::Cell::new(0);

            let replaced = replace_with(
                |new, path| {
                    if let (0, Some(saved)) = (steps.replace(steps.get() + 1), saved) {
                        fs::write(path, saved).unwrap();
                    }
                    displace(new, path)
                },
                &path,
                Some(b"old"),
                b"new",
                ReplacedAccess::Private,
            );

            drop(held);
            assert_eq!(
                (
                    replaced.map_err(|error| error.to_string()),
                    fs::read_to_string(&path).unwrap(),
                ),
                (Ok(replacement), left.to_owned()),
                "access {access:#x}, saved {saved:?}"
            );
        }
    }
}

// Covers: a file others may use, or run, stays so when it is replaced, and a
// new one is as its owner asks; one its user made read-only is refused, which
// replacing it through its folder would get around.
// Owner: config writer
#[cfg(unix)]
#[test]
fn a_replaced_file_keeps_who_may_use_it() {
    use std::os::unix::fs::PermissionsExt;

    use ReplacedAccess::{KeptOrPrivate, KeptOrUmask, Private};

    let directory = tempfile::tempdir().unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let reference = directory.path().join("reference");
    fs::write(&reference, "").unwrap();
    let umask = mode(&reference);
    for (before, access, after) in [
        (Some(0o664), Private, Some(0o600)),
        (Some(0o664), KeptOrPrivate, Some(0o664)),
        (Some(0o755), KeptOrUmask, Some(0o755)),
        (Some(0o444), KeptOrUmask, None),
        (None, KeptOrPrivate, Some(0o600)),
        (None, KeptOrUmask, Some(umask)),
    ] {
        let path = directory.path().join("file");
        if let Some(before) = before {
            fs::write(&path, "old").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(before)).unwrap();
        }
        let expected = before.map(|_| b"old".as_slice());

        let replaced = replace_if_unchanged(&path, expected, b"new", access);

        assert_eq!(
            replaced.ok().map(|_| mode(&path)),
            after,
            "{before:?} {access:?}"
        );
        fs::remove_file(&path).unwrap();
    }
}

// Covers: a file is removed only while it holds what was read; an edit saved
// just before goes back, one saved meanwhile stays, and nothing else is left.
// Owner: config writer
#[test]
fn only_a_file_that_still_holds_what_was_read_is_removed() {
    struct Case {
        name: &'static str,
        /// What someone saves just before and just after the file is taken.
        saved: [Option<&'static str>; 2],
        removal: Replacement,
        left: Option<&'static str>,
    }
    let cases = [
        Case {
            name: "unchanged",
            saved: [None, None],
            removal: Replacement::Done,
            left: None,
        },
        Case {
            name: "saved just before",
            saved: [Some("theirs"), None],
            removal: Replacement::Changed,
            left: Some("theirs"),
        },
        Case {
            name: "saved again since",
            saved: [Some("theirs"), Some("newest")],
            removal: Replacement::Changed,
            left: Some("newest"),
        },
        Case {
            name: "saved anew once removed",
            saved: [None, Some("newest")],
            removal: Replacement::Done,
            left: Some("newest"),
        },
    ];
    for case in cases {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("AGENTS.md");
        fs::write(&path, "old").unwrap();
        let save = |text: Option<&str>| text.map_or(Ok(()), |text| fs::write(&path, text));

        let removal = remove_with(
            |from, to| {
                save(case.saved[0])?;
                fs::rename(from, to)?;
                save(case.saved[1])
            },
            &path,
            Some(b"old"),
        )
        .unwrap();

        let left = fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            (removal, left),
            (
                case.removal,
                case.left.map(str::to_owned).into_iter().collect()
            ),
            "{}",
            case.name
        );
    }
}
