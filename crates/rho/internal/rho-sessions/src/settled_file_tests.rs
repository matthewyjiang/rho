use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, SystemTime},
};

use pretty_assertions::assert_eq;

use super::{
    clock, last_change, read, read_client, read_unless_saving, replace, Times, PATIENCE, QUIET,
    QUIET_WITHOUT_MODE, STEP,
};
use rho_atomic_file::Replacement;

const SUPERVISED: &str =
    "[model]\nprovider = \"xai\"\n\n[behavior]\npermission_mode = \"supervised\"\n";
/// [`SUPERVISED`] with its end not yet written: valid TOML in Bypass.
const CUT: &str = "[model]\nprovider = \"xai\"\n";

struct File {
    _directory: tempfile::TempDir,
    path: PathBuf,
}

impl File {
    fn holding(text: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        fs::write(&path, text).unwrap();
        Self {
            _directory: directory,
            path,
        }
    }

    /// Reads it, calling `meanwhile` at each pause with the number of
    /// pauses before it. What the read gave, and how long it waited.
    fn read_while(
        &self,
        mut meanwhile: impl FnMut(&Path, u32) + 'static,
    ) -> (Result<Option<String>, std::io::ErrorKind>, Duration) {
        let pauses = Rc::new(Cell::new(0));
        let (path, count) = (self.path.clone(), Rc::clone(&pauses));
        clock::on_pause(move |step| {
            assert_eq!(step, STEP);
            meanwhile(&path, count.get());
            count.set(count.get() + 1);
        });
        let text = read(&self.path).map_err(|error| error.kind());
        clock::on_pause(|_| {});
        (text, STEP * pauses.get())
    }

    fn read_alone(&self) -> (Result<Option<String>, std::io::ErrorKind>, Duration) {
        self.read_while(|_, _| {})
    }
}

/// When the file at `path` was last written.
fn written(path: &Path) -> SystemTime {
    let times = last_change(path).unwrap();
    times.modified.max(times.changed)
}

/// Makes every file written so far look long untouched.
fn an_hour_later() {
    clock::set_now(SystemTime::now() + Duration::from_secs(3600));
}

// Covers: a file caught missing, empty, cut off, or not yet parsing is read
// as its finished text, with or without an earlier read to compare with.
// Owner: settled file reads
#[test]
fn a_file_being_saved_is_read_once_whole() {
    for (known, caught) in [
        (false, Some(CUT)),
        (false, Some("")),
        (false, None),
        (true, Some(CUT)),
        (true, Some("")),
        (true, Some("[model")),
        (true, None),
    ] {
        let file = File::holding(SUPERVISED);
        if known {
            file.read_alone().0.unwrap();
        }
        let finished = format!("{SUPERVISED}# edited\n");
        match caught {
            Some(caught) => fs::write(&file.path, caught).unwrap(),
            None => fs::remove_file(&file.path).unwrap(),
        }
        let then = finished.clone();
        let (text, waited) = file.read_while(move |path, pauses| {
            if pauses == 2 {
                fs::write(path, &then).unwrap();
            }
        });
        assert_eq!(
            (text, waited),
            (Ok(Some(finished)), STEP * 3 + QUIET),
            "caught {caught:?}, read before: {known}"
        );
    }
}

// Covers: a file someone really emptied or shortened takes effect; one that
// drops a stricter permission mode, rather than name the default one, only
// after a clearly longer wait.
// Owner: settled file reads
#[test]
fn a_file_left_short_takes_effect() {
    for (left, waits) in [
        ("[behavior]\npermission_mode = \"plan\"\n", QUIET),
        ("[behavior]\npermission_mode = \"bypass\"\n", QUIET),
        (CUT, QUIET_WITHOUT_MODE),
        ("", QUIET_WITHOUT_MODE),
    ] {
        let file = File::holding(SUPERVISED);
        file.read_alone().0.unwrap();
        fs::write(&file.path, left).unwrap();
        assert_eq!(file.read_alone(), (Ok(Some(left.to_owned())), waits));
    }
}

// Covers: a file that lost its permission mode waits the longer time however
// late in a slow save it is read, and the shorter one once it has been left
// that long.
// Owner: settled file reads
#[test]
fn a_lost_permission_mode_is_waited_for_late_in_a_slow_save() {
    for (age, waits) in [
        (QUIET + STEP, QUIET_WITHOUT_MODE),
        (QUIET_WITHOUT_MODE - STEP, QUIET_WITHOUT_MODE),
        (QUIET_WITHOUT_MODE, QUIET),
    ] {
        let file = File::holding(SUPERVISED);
        file.read_alone().0.unwrap();
        fs::write(&file.path, CUT).unwrap();
        clock::set_now(written(&file.path) + age);
        assert_eq!(
            file.read_alone(),
            (Ok(Some(CUT.into())), waits),
            "read {age:?} after the cut"
        );
    }
}

// Covers: a save caught empty is waited out though rho last read the file
// empty too, before a save it never read.
// Owner: settled file reads
#[test]
fn text_read_before_is_waited_for_when_written_again() {
    let file = File::holding("");
    file.read_alone().0.unwrap();
    // Another time than the last read's, however coarse the file system's.
    let written = written(&file.path) + Duration::from_secs(1);
    let emptied = fs::File::options().write(true).open(&file.path).unwrap();
    emptied.set_modified(written).unwrap();
    let (text, waited) = file.read_while(|path, pauses| {
        if pauses == 0 {
            fs::write(path, SUPERVISED).unwrap();
        }
    });
    assert_eq!((text, waited), (Ok(Some(SUPERVISED.into())), STEP + QUIET));
}

// Covers: a file still changing when the wait ends gives no settings, and
// the wait has an end.
// Owner: settled file reads
#[test]
fn a_file_that_keeps_changing_is_refused() {
    let file = File::holding(CUT);
    let (text, waited) = file.read_while(|path, pauses| {
        fs::write(path, format!("{CUT}# {pauses}\n")).unwrap();
    });
    assert_eq!(
        (text, waited),
        (Err(std::io::ErrorKind::ResourceBusy), QUIET + PATIENCE)
    );
}

// Covers: a file nobody touched, one read before, and rho's own write cost
// no wait, while a time in the future or set back hides no save.
// Owner: settled file reads
#[test]
fn only_a_file_that_may_be_changing_is_waited_for() {
    let none = Duration::ZERO;
    let file = File::holding(SUPERVISED);
    an_hour_later();
    assert_eq!(file.read_alone(), (Ok(Some(SUPERVISED.into())), none));

    // Times that call a cut file old, as a server with a slow clock gives.
    fs::write(&file.path, CUT).unwrap();
    an_hour_later();
    let (text, waited) = file.read_while(|path, pauses| {
        if pauses == 0 {
            fs::write(path, SUPERVISED).unwrap();
        }
    });
    assert_eq!((text, waited), (Ok(Some(SUPERVISED.into())), STEP + QUIET));

    let future = File::holding(CUT);
    clock::set_now(SystemTime::now() - Duration::from_secs(3600));
    assert_eq!(
        future.read_alone(),
        (Ok(Some(CUT.into())), QUIET_WITHOUT_MODE)
    );
    assert_eq!(future.read_alone(), (Ok(Some(CUT.into())), none));

    let replaced = replace(
        &future.path,
        Some(&fs::read_to_string(&future.path).unwrap()),
        SUPERVISED,
    )
    .unwrap();
    assert_eq!(replaced, Replacement::Done);
    assert_eq!(future.read_alone(), (Ok(Some(SUPERVISED.into())), none));
}

// Covers: a config named without its directory, as `--config rho.toml`, is
// waited for too when an editor has just removed it.
// Owner: settled file reads
#[test]
fn a_missing_file_named_without_its_directory_is_waited_for() {
    let waited = Rc::new(Cell::new(Duration::ZERO));
    let total = Rc::clone(&waited);
    clock::on_pause(move |step| total.set(total.get() + step));
    let text = read(Path::new("no-such-rho-config.toml")).unwrap();
    assert_eq!((text, waited.get()), (None, QUIET));
}

// Covers: a process that has not read the file waits for a permission mode
// it does not find only until the file has been left alone for the longer
// time, counting the time before it started; one that names a mode, or was
// saved long ago, is not held up by that.
// Owner: settled file reads
#[test]
fn a_first_read_waits_for_a_mode_in_a_file_just_saved() {
    const BYPASS: &str = "[behavior]\npermission_mode = \"bypass\"\n";
    let half = QUIET_WITHOUT_MODE / 2;
    for (text, age, waits) in [
        (CUT, Duration::ZERO, QUIET_WITHOUT_MODE),
        ("[behav", Duration::ZERO, QUIET_WITHOUT_MODE),
        (CUT, half, half),
        (CUT, QUIET_WITHOUT_MODE, Duration::ZERO),
        (SUPERVISED, Duration::ZERO, QUIET),
        (CUT, QUIET - STEP, QUIET_WITHOUT_MODE - QUIET + STEP),
        ("permission_mode = \"plan\"\n", Duration::ZERO, QUIET),
        (BYPASS, Duration::ZERO, QUIET),
        (BYPASS, half, Duration::ZERO),
    ] {
        let file = File::holding(text);
        clock::set_now(written(&file.path) + age);
        assert_eq!(
            file.read_alone(),
            (Ok(Some(text.to_owned())), waits),
            "{text:?}, saved {age:?} ago"
        );
    }
}

// Covers: a file that was no TOML when it was first read, or had a mistyped
// key, says nothing of its mode, so the save that repairs it is waited for as
// on a first read.
// Owner: settled file reads
#[test]
fn a_file_first_read_broken_may_still_miss_its_mode() {
    for broken in ["[mod", "[behavior]\npermision_mode = \"plan\"\n"] {
        let file = File::holding(broken);
        an_hour_later();
        file.read_alone().0.unwrap();
        fs::write(&file.path, CUT).unwrap();
        clock::set_now(written(&file.path));
        let late = QUIET + STEP;
        let read = file.read_while(move |path, pauses| {
            if late == STEP * pauses {
                fs::write(path, SUPERVISED).unwrap();
            }
        });
        assert_eq!(
            read,
            (Ok(Some(SUPERVISED.to_owned())), late + STEP + QUIET),
            "{broken}"
        );
    }
}

// Covers: a file repaired long ago is read at once though it sets no mode: the
// broken text read before is no sign that it lost one.
// Owner: settled file reads
#[test]
fn a_file_repaired_long_ago_is_not_waited_for() {
    let file = File::holding("[mod");
    an_hour_later();
    file.read_alone().0.unwrap();
    fs::write(&file.path, CUT).unwrap();
    clock::set_now(written(&file.path) + Duration::from_secs(3600));
    assert_eq!(
        file.read_alone(),
        (Ok(Some(CUT.to_owned())), Duration::ZERO)
    );
}

// Covers: a file read before that changed without losing anything is waited
// for from the look at it, not from the change, so a pause in a save that
// began before the look is not cut short.
// Owner: settled file reads
#[test]
fn a_change_just_made_is_waited_for_from_the_look() {
    let file = File::holding(CUT);
    file.read_alone().0.unwrap();
    let longer = format!("{CUT}# more\n");
    fs::write(&file.path, &longer).unwrap();
    clock::set_now(written(&file.path) + QUIET - STEP);
    assert_eq!(file.read_alone(), (Ok(Some(longer)), QUIET));
}

// Covers: a first read of a file that changes meanwhile waits no longer for
// a mode than one that stays the same, save for the shorter time after the
// last change.
// Owner: settled file reads
#[test]
fn a_first_read_waits_for_a_mode_only_so_long_in_all() {
    let late = QUIET_WITHOUT_MODE - STEP * 2;
    for (missing, written_at, waits) in [
        (true, STEP * 3, QUIET_WITHOUT_MODE),
        (false, late, late + STEP + QUIET),
    ] {
        let file = File::holding("");
        if missing {
            fs::remove_file(&file.path).unwrap();
        }
        assert_eq!(
            file.read_while(move |path, pauses| {
                if written_at == STEP * pauses {
                    fs::write(path, CUT).unwrap();
                }
            }),
            (Ok(Some(CUT.to_owned())), waits),
            "caught missing: {missing}"
        );
    }
}

// Covers: the wait goes by the time that passed, not by the pauses asked for,
// so on a machine where each takes longer a read still ends within the limit,
// for a file left alone and for one that keeps changing.
// Owner: settled file reads
#[test]
fn a_slow_machine_does_not_wait_longer() {
    for (changes, waits) in [
        (false, QUIET_WITHOUT_MODE + STEP * 2),
        (true, QUIET_WITHOUT_MODE + QUIET),
    ] {
        let file = File::holding(CUT);
        let started = clock::monotonic();
        let (text, _) = file.read_while(move |path, pauses| {
            // Three times as long as asked.
            clock::pass(STEP * 2);
            if changes {
                fs::write(path, format!("{CUT}# {pauses}\n")).unwrap();
            }
        });
        assert_eq!(
            (text.is_err(), clock::monotonic() - started),
            (changes, waits)
        );
    }
}

// Covers: a file's age goes by its last change, whatever a program set the
// modification time to; a time in whole seconds hides no recent save, and
// a change in the future has no age.
// Owner: settled file reads
#[test]
fn a_files_age_trusts_no_time_too_far() {
    let at = |ms| SystemTime::UNIX_EPOCH + Duration::from_millis(ms);
    for (modified, changed, age) in [
        (7_250, 7_250, Some(3_250)),
        (7_000, 7_000, Some(1_500)),
        (9_000, 9_000, Some(0)),
        (99_250, 7_250, Some(3_250)),
        (1_250, 7_250, Some(3_250)),
        (1_250, 11_250, None),
    ] {
        let times = Times {
            modified: at(modified),
            changed: at(changed),
        };
        assert_eq!(
            times.age(at(10_500)),
            age.map(Duration::from_millis),
            "modified {modified}, changed {changed}"
        );
    }
}

// Covers: a recent save refuses a keypress without waiting. A file made
// shorter long ago gets the short check, as the file's times can be wrong.
// Owner: settled file reads
#[test]
fn a_keypress_does_not_wait_for_a_recent_save() {
    let file = File::holding(SUPERVISED);
    file.read_alone().0.unwrap();
    fs::write(&file.path, "").unwrap();
    let saved = written(&file.path);
    clock::on_pause(|_| panic!("it waits"));
    for age in [Duration::ZERO, QUIET] {
        clock::set_now(saved + age);
        assert_eq!(
            read_unless_saving(&file.path).unwrap_err().kind(),
            std::io::ErrorKind::ResourceBusy
        );
    }
    clock::set_now(saved + QUIET_WITHOUT_MODE);
    clock::on_pause(|_| {});
    let start = clock::monotonic();
    assert_eq!(read_unless_saving(&file.path).unwrap(), Some(String::new()));
    assert_eq!(clock::monotonic() - start, QUIET);
}

// Covers: with no config, other files that come and go in its folder are not
// a save of it; a config removed since it was read is.
// Owner: settled file reads
#[test]
fn a_config_that_was_never_there_is_not_being_saved() {
    for (known, asked) in [(None, false), (Some(SUPERVISED), true)] {
        let file = File::holding(SUPERVISED);
        if known.is_none() {
            fs::remove_file(&file.path).unwrap();
        }
        assert_eq!(file.read_alone().0.unwrap().as_deref(), known);
        fs::write(file.path.with_file_name("other"), "").unwrap();
        if known.is_some() {
            fs::remove_file(&file.path).unwrap();
        }
        clock::set_now(written(file.path.parent().unwrap()));
        assert_eq!(
            read_unless_saving(&file.path).is_err(),
            asked,
            "read before: {known:?}"
        );
    }
}

// Covers: a client's settings, which name no permission mode, are not waited
// for as if one were missing.
// Owner: settled file reads
#[test]
fn a_clients_settings_miss_no_mode() {
    let waited = Rc::new(Cell::new(Duration::ZERO));
    let total = Rc::clone(&waited);
    clock::on_pause(move |step| total.set(total.get() + step));
    let file = File::holding(CUT);
    let text = read_client(&file.path).unwrap();
    assert_eq!((text.as_deref(), waited.get()), (Some(CUT), QUIET));
}

// Covers: a file reached through a linked folder, as a linked home, is the
// one read before by its own path, so its reader does not wait again.
// Owner: settled file reads
#[cfg(unix)]
#[test]
fn a_file_is_the_same_through_a_linked_folder() {
    let file = File::holding(CUT);
    file.read_alone().0.unwrap();
    let home = tempfile::tempdir().unwrap();
    let link = home.path().join("linked");
    std::os::unix::fs::symlink(file.path.parent().unwrap(), &link).unwrap();
    clock::on_pause(|_| panic!("it waits"));
    let text = read(&link.join("config.toml")).unwrap();
    assert_eq!(text.as_deref(), Some(CUT));
}
