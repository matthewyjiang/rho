use std::{cell::Cell, io::Write as _, process::Command};

use pretty_assertions::assert_eq;
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

use super::{
    super::{replace_if_unchanged, replace_with, ReplacedAccess, Replacement},
    *,
};

/// The access control list of the file at `path`, with whether it is
/// protected from its folder's and which entries came from there.
fn list(path: &Path) -> AccessList {
    AccessList::of(&File::open(path).unwrap()).unwrap()
}

/// How many files are beside the one at `path`, with it.
fn files(path: &Path) -> usize {
    fs::read_dir(path.parent().unwrap()).unwrap().count()
}

// Covers: a file Windows refuses to open just as rho replaces it reads as one
// the user may not read; and one they may not read is waited for without end.
// Owner: atomic file on Windows
#[test]
fn a_refused_read_counts_once_it_lasts() {
    for (refusals, text) in [(2, Some("text")), (u32::MAX, None)] {
        let left = Cell::new(refusals);
        let read = read_past_refusals(|| {
            if left.get() == 0 {
                return Ok("text".into());
            }
            left.set(left.get() - 1);
            Err(io::ErrorKind::PermissionDenied.into())
        });
        assert_eq!(read.ok().as_deref(), text, "{refusals} refusals");
    }
}

// Covers: a replaced file is open to more people than before, for good or
// while its new text waits beside it, or follows its folder's list when it
// did not.
// Owner: atomic file on Windows
#[test]
fn a_replaced_file_keeps_its_access_control_list() {
    // `S-1-1-0` is everyone.
    for (name, change) in [
        ("inherits and has its own", &["/grant", "*S-1-1-0:(R)"][..]),
        (
            "protected",
            &["/inheritance:r", "/grant:r", "*S-1-3-4:(F)"][..],
        ),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.toml");
        fs::write(&path, "old").unwrap();
        let changed = Command::new("icacls").arg(&path).args(change).output();
        let changed = changed.unwrap();
        assert!(changed.status.success(), "{name}");
        let before = list(&path);

        let staged = super::super::stage(
            &path,
            b"staged",
            ReplacedAccess::Private,
            /*replaces*/ true,
        )
        .unwrap();
        let waiting = list(&staged);
        let new = folder.path().join("new");
        fs::write(&new, "new").unwrap();
        rename_over(|from, to| fs::hard_link(from, to), &new, &path).unwrap();
        let renamed = list(&path);
        let replaced =
            replace_if_unchanged(&path, Some(b"new"), b"newer", ReplacedAccess::Private).unwrap();

        assert_eq!(replaced, Replacement::Done, "{name}");
        for after in [waiting, renamed, list(&path)] {
            assert!(before.same_access(&after), "{name}: access changed");
        }
    }
}

// Covers: replacing a file discards metadata held in a named stream.
// Owner: atomic file on Windows
#[test]
fn a_save_preserves_named_streams() {
    for protected in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.toml");
        let stream = folder.path().join("config.toml:origin");
        fs::write(&path, "old").unwrap();
        fs::write(&stream, "source").unwrap();

        if protected {
            // A protected, owner-only file must not acquire grants from its folder.
            let changed = Command::new("icacls")
                .arg(&path)
                .args(["/inheritance:r", "/grant:r", "*S-1-3-4:(F)"])
                .output()
                .unwrap();
            assert!(changed.status.success());
        }
        let before = list(&path);
        let created = fs::metadata(&path).unwrap().created().unwrap();
        let saved =
            replace_if_unchanged(&path, Some(b"old"), b"new", ReplacedAccess::KeptOrPrivate)
                .unwrap();
        let after = list(&path);
        assert!(
            before.same_access(&after) || (!protected && before.only_inherits_duplicates(&after)),
            "access changed, protected={protected}"
        );
        assert_eq!(fs::metadata(&path).unwrap().created().unwrap(), created);
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(files(&path), 1);

        assert_eq!(saved, Replacement::Done);
        assert_eq!(fs::read_to_string(stream).unwrap(), "source");
    }
}

// Covers: a save fails where the file system makes no second name, as FAT.
// Owner: atomic file on Windows
#[test]
fn a_file_that_cannot_be_linked_is_still_replaced() {
    let folder = tempfile::tempdir().unwrap();
    let [path, new] = ["config.toml", "new"].map(|name| folder.path().join(name));
    fs::write(&path, "old").unwrap();
    fs::write(&new, "new").unwrap();

    let old = displace_by(|_, _| Err(unsupported("no links here")), &new, &path).unwrap();

    let read = |path| fs::read_to_string(path).unwrap();
    assert_eq!(
        (read(&path), read(&old), files(&path)),
        ("new".into(), "old".into(), 2)
    );
}

// Covers: text a program writes into the file it has open, while rho puts a
// new one there, is lost silently.
// Owner: atomic file on Windows
#[test]
fn text_written_into_the_open_file_during_the_swap_goes_back() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("config.toml");
    fs::write(&path, "old").unwrap();
    let open = OpenOptions::new().write(true).open(&path).unwrap();
    let written = Cell::new(false);
    let link = |from: &Path, to: &Path| {
        fs::hard_link(from, to)?;
        if !written.replace(true) {
            (&open).write_all(b"theirs")?;
        }
        Ok(())
    };

    let replaced = replace_with(
        |new, path| displace_by(link, new, path),
        &path,
        Some(b"old"),
        b"new",
        ReplacedAccess::Private,
    );

    assert_eq!(
        (replaced.unwrap(), fs::read_to_string(&path).unwrap()),
        (Replacement::Changed, "theirs".into())
    );
}

// Covers: a save Windows refuses leaves the old file cut or gone, or a second
// name of it behind.
// Owner: atomic file on Windows
#[test]
fn a_refused_save_leaves_only_the_old_file() {
    for (name, code) in [("read-only", 5), ("open without shared deletion", 32)] {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.toml");
        fs::write(&path, "old").unwrap();
        let writable = fs::metadata(&path).unwrap().permissions();
        let held = (code == 32).then(|| {
            OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(&path)
                .unwrap()
        });
        if held.is_none() {
            let mut read_only = writable.clone();
            read_only.set_readonly(true);
            fs::set_permissions(&path, read_only).unwrap();
        }

        let refused = replace_if_unchanged(&path, Some(b"old"), b"new", ReplacedAccess::Private);

        let ReplaceError::Io(error) = refused.unwrap_err() else {
            panic!("{name}: the old file was moved away");
        };
        let cause = if held.is_some() {
            error.downcast::<Busy>().expect("sharing conflict").0
        } else {
            error
        };
        assert_eq!(
            (
                cause.raw_os_error(),
                fs::read_to_string(&path).unwrap(),
                files(&path)
            ),
            (Some(code), "old".into(), 1),
            "{name}"
        );
        drop(held);
        fs::set_permissions(&path, writable).unwrap();
    }
}

// Covers: a short-lived reader sends a save through a gap, or the retry
// overwrites an edit made while the reader had the file open.
// Owner: atomic file on Windows
#[test]
fn a_save_rechecks_the_file_when_a_reader_releases_it() {
    for (hold_staged, edit, outcome, text) in [
        (false, false, Replacement::Done, "new"),
        (true, false, Replacement::Done, "new"),
        (false, true, Replacement::Changed, "theirs"),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.toml");
        fs::write(&path, "old").unwrap();
        let writable = fs::metadata(&path).unwrap().permissions();
        let attempts = Cell::new(0);
        let before = list(&path);
        let replaced = replace_with(
            |new, path| {
                attempts.set(attempts.get() + 1);
                // The original blocks the DELETE probe; the staged file
                // instead lets us reach a refusal at rename itself.
                let held = (attempts.get() == 1).then(|| {
                    OpenOptions::new()
                        .read(true)
                        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                        .open(if hold_staged { new } else { path })
                        .unwrap()
                });
                let result = displace(new, path);
                if let Some(reader) = held {
                    assert!(result.is_err());
                    assert_eq!(fs::read(path).unwrap(), b"old");
                    assert_eq!(files(path), 2);
                    drop(reader);
                    if edit {
                        fs::write(path, "theirs").unwrap();
                        let mut read_only = writable.clone();
                        read_only.set_readonly(true);
                        fs::set_permissions(path, read_only).unwrap();
                    }
                }
                result
            },
            &path,
            Some(b"old"),
            b"new",
            ReplacedAccess::KeptOrPrivate,
        )
        .unwrap();
        assert_eq!(
            (replaced, attempts.get()),
            (outcome, if edit { 1 } else { 2 })
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        fs::set_permissions(&path, writable).unwrap();
        assert!(before.same_access(&list(&path)), "access changed");
        assert_eq!(files(&path), 1);
    }
}
