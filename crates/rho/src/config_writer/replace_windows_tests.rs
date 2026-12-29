use std::{cell::Cell, io::Write as _, process::Command};

use pretty_assertions::assert_eq;
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

use super::{
    super::{replace_if_unchanged, replace_with, ReplacedAccess, Replacement},
    *,
};
use crate::{hooks::HookCatalog, workspace::ProjectTrust};

/// The access control list of the file at `path`, with whether it is
/// protected from its folder's and which entries came from there.
fn list(path: &Path) -> AccessList {
    AccessList::of(&File::open(path).unwrap()).unwrap()
}

/// How many files are beside the one at `path`, with it.
fn files(path: &Path) -> usize {
    fs::read_dir(path.parent().unwrap()).unwrap().count()
}

// Covers: a session that starts while the hooks file is saved finds no hooks,
// and so runs without the one that blocks a tool.
// Owner: config writer on Windows
#[test]
fn hooks_are_there_while_their_file_is_saved() {
    let mut passed = true;
    let mut failed_catalog = None;
    for _ in 0..20 {
        passed &= trial(Method::Standard, Mode::Transient, &mut failed_catalog).valid;
    }
    for method in [Method::Standard, Method::Posix, Method::NamedStream] {
        passed &= trial(method, Mode::Control, &mut failed_catalog).valid;
        let mut exposed = 0;
        let mut losses = 0;
        let mut unexposed_losses = 0;
        for _ in 0..20 {
            let single = trial(method, Mode::Single, &mut failed_catalog);
            if single.call_overlap {
                exposed += 1;
                losses += usize::from(!single.valid);
            } else {
                unexposed_losses += usize::from(!single.valid);
            }
        }
        report(&format!("{method:?} single call-exposed={exposed} losses={losses} unexposed={} unexposed_losses={unexposed_losses} zero_exposure_inconclusive={}", 20-exposed, exposed==0));
        passed &= losses == 0 && unexposed_losses == 0;
        passed &= trial(method, Mode::Stress, &mut failed_catalog).valid;
    }
    if let Some(hooks) = failed_catalog {
        assert_eq!(
            (hooks.has_blocking_hooks(), hooks.problems()),
            (true, &[][..])
        );
    }
    assert!(passed);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Standard,
    Posix,
    NamedStream,
}

pub(super) fn rename(new: &Path, path: &Path) -> io::Result<()> {
    use std::{
        mem::{offset_of, size_of},
        os::windows::{ffi::OsStrExt, io::AsRawHandle as _},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FileRenameInfoEx, SetFileInformationByHandle, DELETE, FILE_RENAME_INFO,
    };
    if METHOD.get() != Method::Posix {
        stage("rename");
        return fs::rename(new, path);
    }
    stage("open for POSIX rename");
    let file = OpenOptions::new().access_mode(DELETE).open(new)?;
    let name: Vec<_> = path.as_os_str().encode_wide().collect();
    let bytes = name.len() * size_of::<u16>();
    let size = size_of::<FILE_RENAME_INFO>() + bytes;
    let mut buffer =
        vec![FILE_RENAME_INFO::default(); size.div_ceil(size_of::<FILE_RENAME_INFO>())];
    // FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS
    buffer[0].Anonymous.Flags = 1 | 2;
    buffer[0].FileNameLength = bytes as u32;
    let ptr = buffer.as_mut_ptr().cast::<u8>();
    // SAFETY: the aligned buffer includes the header plus the full UTF-16 name;
    // the file and the buffer stay live through this synchronous call.
    let ok = unsafe {
        ptr.add(offset_of!(FILE_RENAME_INFO, FileName))
            .cast::<u16>()
            .copy_from_nonoverlapping(name.as_ptr(), name.len());
        stage("rename");
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfoEx,
            ptr.cast(),
            size as u32,
        )
    };
    let result = if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    };
    end_call();
    result
}

use std::{cell::RefCell, collections::BTreeMap, sync::mpsc, time::Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Transient,
    Control,
    Single,
    Stress,
}

#[derive(Default)]
struct Swap {
    stage: &'static str,
    fallback: Option<String>,
    calls: Vec<(&'static str, Instant)>,
}

thread_local! {
    static METHOD: Cell<Method> = const { Cell::new(Method::Standard) };
    static SWAP: RefCell<Swap> = RefCell::default();
    static READY: RefCell<Option<mpsc::Sender<Instant>>> = const { RefCell::new(None) };
}

pub(super) fn stage(name: &'static str) {
    if name == "rename" || name == "ReplaceFileW" {
        if let Some(ready) = READY.take() {
            ready.send(Instant::now()).unwrap();
        }
    }
    SWAP.with_borrow_mut(|swap| {
        swap.stage = name;
        if matches!(name, "rename" | "ReplaceFileW") {
            swap.calls.push((name, Instant::now()));
        }
    });
}

pub(super) fn end_call() {
    SWAP.with_borrow_mut(|swap| {
        if swap.calls.len() % 2 == 1 {
            swap.calls.push(("end", Instant::now()));
        }
    });
}

pub(super) fn fallback(error: &io::Error) {
    SWAP.with_borrow_mut(|swap| {
        swap.fallback = Some(format!(
            "{} {:?} {:?} {error}",
            swap.stage,
            error.kind(),
            error.raw_os_error()
        ));
    });
}

fn report(line: &str) {
    eprintln!("{line}");
    if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        let mut file = OpenOptions::new().append(true).open(path).unwrap();
        writeln!(file, "    {line}").unwrap();
    }
}

struct Trial {
    valid: bool,
    call_overlap: bool,
}

fn trial(method: Method, mode: Mode, failed_catalog: &mut Option<HookCatalog>) -> Trial {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("hooks.toml");
    let texts = ["1s", "10s"].map(|timeout| {
        format!(
            "version = 1\n[[hook]]\nid = \"guard\"\non = \"before_tool_use\"\ntools = [\"bash\"]\ncommand = [\"git\"]\ntimeout = \"{timeout}\"\n"
        )
    });
    fs::write(&path, &texts[0]).unwrap();
    let stream = home.path().join("hooks.toml:origin");
    if method == Method::NamedStream {
        fs::write(&stream, "source").unwrap();
    }
    // A new file has neither attribute.
    let marked = Command::new("attrib")
        .args(["+h", "+i"])
        .arg(&path)
        .status();
    assert!(marked.unwrap().success());

    if mode == Mode::Control {
        let volume = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[IO.DriveInfo]::new([IO.Path]::GetPathRoot($env:TEMP)).DriveFormat",
            ])
            .output()
            .unwrap();
        assert!(volume.status.success());
        report(&format!(
            "Windows hooks fixture filesystem={}",
            String::from_utf8_lossy(&volume.stdout).trim()
        ));
    }
    let original = list(&path);
    let mut observations = Vec::new();
    let mut reads = BTreeMap::new();
    let mut failures = 0;
    let mut discover = || {
        let (hooks, (start, end, result)) = HookCatalog::observe_user_read(&path, || {
            HookCatalog::discover(Some(home.path()), None, ProjectTrust::Trusted)
        });
        let state = match result {
            Ok(text) if text == texts[0] => "1s".to_owned(),
            Ok(text) if text == texts[1] => "10s".to_owned(),
            Ok(text) if text.is_empty() => "empty".to_owned(),
            Ok(text) if texts.iter().any(|full| full.starts_with(&text)) => {
                format!("prefix {} bytes", text.len())
            }
            Ok(text) => format!("unknown {} bytes", text.len()),
            Err(error) => format!("error {error:?}"),
        };
        let loaded = hooks.files() == std::slice::from_ref(&path);
        let blocking = hooks.has_blocking_hooks();
        let problems = hooks.problems().len();
        let valid = loaded && blocking && problems == 0 && matches!(state.as_str(), "1s" | "10s");
        let detail = format!("{state} loaded={loaded} blocking={blocking} problems={problems}");
        let failure = (!valid).then(|| detail.clone());
        *reads.entry(detail).or_insert(0usize) += 1;
        failures += usize::from(!valid);
        observations.push((start, end, valid, failure));
        if (!blocking || problems != 0) && failed_catalog.is_none() {
            *failed_catalog = Some(hooks);
        }
    };
    if mode == Mode::Control {
        discover();
    }
    let held = (mode == Mode::Transient).then(|| {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&path)
            .unwrap();
        (file, Instant::now())
    });
    const TRANSIENT_LIMIT: usize = 8192;
    let mut recovered = true;
    let mut expected_result = true;
    let mut saves = Vec::new();
    let count = if mode == Mode::Stress { 200 } else { 1 };
    let (ready, wait) = mpsc::channel();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                METHOD.set(method);
                if matches!(mode, Mode::Single | Mode::Transient) {
                    READY.replace(Some(ready));
                }
                for save in 0..count {
                    let (old, new) = (&texts[save % 2], &texts[(save + 1) % 2]);
                    let start = Instant::now();
                    let replaced = replace_if_unchanged(
                        &path,
                        Some(old.as_bytes()),
                        new.as_bytes(),
                        ReplacedAccess::KeptOrPrivate,
                    );
                    saves.push((
                        start,
                        Instant::now(),
                        SWAP.take(),
                        matches!(&replaced, Ok(Replacement::Done)),
                    ));
                    if mode == Mode::Transient {
                        if let Err(ReplaceError::Io(error)) = &replaced {
                            report(&format!(
                                "Transient refused {:?} {:?}",
                                error.kind(),
                                error.raw_os_error()
                            ));
                            expected_result = matches!(error.raw_os_error(), Some(5 | 32));
                            continue;
                        }
                    }
                    assert_eq!(replaced.unwrap(), Replacement::Done);
                }
            });
            match mode {
                Mode::Control => {
                    writer.join().unwrap();
                    discover();
                }
                Mode::Single => {
                    wait.recv().unwrap();
                    discover();
                }
                Mode::Transient => {
                    let (file, acquired) = held.unwrap();
                    let target = &path;
                    let holder = scope.spawn(move || {
                        let signal = wait.recv().unwrap();
                        // timing-ok: model a 3 ms competing open from the swap signal; measure actual release.
                        std::thread::sleep(
                            std::time::Duration::from_millis(3).saturating_sub(signal.elapsed()),
                        );
                        drop(file);
                        let released = Instant::now();
                        let probe = OpenOptions::new()
                            .access_mode(windows_sys::Win32::Storage::FileSystem::DELETE)
                            .open(target);
                        let checked = Instant::now();
                        (signal, released, checked, probe.map(drop))
                    });
                    // One short hold should need fewer reads than the previous 200-save run.
                    for _ in 0..TRANSIENT_LIMIT {
                        if writer.is_finished() && holder.is_finished() {
                            break;
                        }
                        discover();
                    }
                    let (signal, released, checked, probe) = holder.join().unwrap();
                    report(&format!("Transient acquired={acquired:?} signal={signal:?} released={released:?} delete_access_checked={checked:?} result={probe:?}"));
                    recovered = probe.is_ok();
                }
                Mode::Stress => {
                    while !writer.is_finished() {
                        discover();
                    }
                }
            }
        });
    }));
    if mode == Mode::Transient {
        for (start, end, swap, done) in &saves {
            report(&format!(
                "Transient save={start:?}..{end:?} done={done} calls={:?}",
                swap.calls
            ));
        }
    }
    let mut branches = BTreeMap::new();
    for (_, _, swap, _) in &saves {
        *branches
            .entry((swap.stage, &swap.fallback))
            .or_insert(0usize) += 1;
    }
    let mut concurrent = 0;
    let mut exposed_saves = std::collections::BTreeSet::new();
    let mut affected_saves = std::collections::BTreeSet::new();
    let mut overlaps = BTreeMap::new();
    let mut samples = 0;
    for (start, end, valid, failure) in &observations {
        let mut during = false;
        for (index, (before, after, swap, _)) in saves.iter().enumerate() {
            if start >= after || end <= before {
                continue;
            }
            during = true;
            exposed_saves.insert(index + 1);
            if !valid {
                affected_saves.insert(index + 1);
            }
            if !valid && samples < 3 {
                samples += 1;
                report(&format!(
                    "{method:?} {mode:?} failed read {failure:?} {start:?}..{end:?} overlaps save {} {:?} {:?}",
                    index + 1,
                    swap.fallback,
                    swap.calls
                ));
            }
            for pair in swap.calls.chunks_exact(2) {
                if *start < pair[1].1 && *end > pair[0].1 {
                    *overlaps.entry((pair[0].0, *valid)).or_insert(0usize) += 1;
                }
            }
        }
        if !valid && !during && samples < 3 {
            samples += 1;
            report(&format!(
                "{method:?} {mode:?} failed read {failure:?} {start:?}..{end:?} outside saves"
            ));
        }
        concurrent += usize::from(during);
    }
    if mode == Mode::Transient && observations.len() == TRANSIENT_LIMIT {
        report(&format!("Transient read cap reached: {TRANSIENT_LIMIT}"));
    }
    let done = saves.iter().filter(|s| s.3).count();
    let exposed = exposed_saves.len();
    let affected = affected_saves.len();
    report(&format!("{method:?} {mode:?} exposed_saves={exposed} saves_overlapping_failed_reads={affected} attempts={} done={done} branches={branches:?} observations={} concurrent={concurrent} failures={failures} reads={reads:?} call_overlaps_by_valid={overlaps:?}", saves.len(), observations.len()));
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
    assert_eq!(original, list(&path));
    assert_eq!(fs::read_to_string(&path).unwrap(), texts[done % 2]);
    if mode == Mode::Transient {
        assert_eq!(files(&path), 1);
    }
    if method == Method::NamedStream {
        assert_eq!(fs::read_to_string(&stream).unwrap(), "source");
        assert!(saves.iter().all(|(_, _, swap, _)| swap.stage == "replaced"));
    }
    Trial {
        call_overlap: !overlaps.is_empty(),
        valid: recovered
            && expected_result
            && failures == 0
            && !observations.is_empty()
            && (mode != Mode::Control || reads.len() == 2),
    }
}

// Covers: a replaced file is open to more people than before, for good or
// while its new text waits beside it, or follows its folder's list when it
// did not.
// Owner: config writer on Windows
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
        assert!(changed.status.success(), "{name}: {changed:?}");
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
        assert_eq!([&waiting, &renamed, &list(&path)], [&before; 3], "{name}");
    }
}

// Covers: replacing a file discards metadata held in a named stream.
// Owner: config writer on Windows
#[test]
fn a_save_preserves_named_streams() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("config.toml");
    let stream = folder.path().join("config.toml:origin");
    fs::write(&path, "old").unwrap();
    fs::write(&stream, "source").unwrap();

    let saved = replace_if_unchanged(&path, Some(b"old"), b"new", ReplacedAccess::Private).unwrap();

    assert_eq!(saved, Replacement::Done);
    assert_eq!(fs::read_to_string(stream).unwrap(), "source");
}

// Covers: a save fails where the file system makes no second name, as FAT.
// Owner: config writer on Windows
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
// Owner: config writer on Windows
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
// Owner: config writer on Windows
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
        assert_eq!(
            (
                error.raw_os_error(),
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
