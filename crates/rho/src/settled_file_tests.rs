use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, SystemTime},
};

use pretty_assertions::assert_eq;

use super::{
    check_settled, clock, last_change, read, replace, Times, PATIENCE, QUIET, QUIET_WITHOUT_MODE,
    STEP,
};
use crate::config_writer::Replacement;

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
    #[cfg(unix)]
    return times.modified.max(times.changed);
    #[cfg(not(unix))]
    times.modified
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
        ("", Duration::ZERO, QUIET_WITHOUT_MODE),
        ("[behav", Duration::ZERO, QUIET_WITHOUT_MODE),
        (CUT, half, half),
        (CUT, QUIET_WITHOUT_MODE, Duration::ZERO),
        (SUPERVISED, Duration::ZERO, QUIET),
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

// Covers: a first read of a file that changes meanwhile waits no longer for
// a mode than one that stays the same, save for the shorter time after the
// last change; the finished text of a slow save is what it takes.
// Owner: settled file reads
#[test]
fn a_first_read_waits_for_a_mode_only_so_long_in_all() {
    let late = QUIET_WITHOUT_MODE - STEP * 2;
    for (caught, changes, text, waits) in [
        // Caught missing, then without a mode to the end.
        (None, vec![(STEP * 3, CUT)], CUT, QUIET_WITHOUT_MODE),
        (Some(""), vec![(late, CUT)], CUT, late + STEP + QUIET),
        (
            Some(CUT),
            vec![(late, SUPERVISED)],
            SUPERVISED,
            late + STEP + QUIET,
        ),
    ] {
        let file = File::holding("");
        match caught {
            Some(caught) => fs::write(&file.path, caught).unwrap(),
            None => fs::remove_file(&file.path).unwrap(),
        }
        assert_eq!(
            file.read_while(move |path, pauses| {
                for (at, text) in &changes {
                    if *at == STEP * pauses {
                        fs::write(path, text).unwrap();
                    }
                }
            }),
            (Ok(Some(text.to_owned())), waits),
            "caught {caught:?}"
        );
    }
}

// Covers: a file's age goes by the latest time that is not in the future, a
// time in whole seconds hides no recent save, and with every time in the
// future the age is unknown.
// Owner: settled file reads
#[test]
fn a_files_age_trusts_no_time_too_far() {
    let at = |ms| SystemTime::UNIX_EPOCH + Duration::from_millis(ms);
    // `changed` counts on Unix only.
    let times = |modified, _changed| Times {
        modified: at(modified),
        #[cfg(unix)]
        changed: at(_changed),
    };
    let now = at(10_500);
    for (modified, changed, age) in [
        (7_250, 7_250, Some(3_250)),
        (7_000, 7_000, Some(1_500)),
        (9_000, 9_000, Some(0)),
        (11_250, 11_250, None),
        #[cfg(unix)]
        (99_250, 7_250, Some(3_250)),
        #[cfg(unix)]
        (1_250, 7_250, Some(3_250)),
    ] {
        assert_eq!(
            times(modified, changed).age(now),
            age.map(Duration::from_millis),
            "modified {modified}, changed {changed}"
        );
    }
}

// Covers: asking whether a file is being saved never waits, and asking
// again takes a file that stayed the same, also one whose time is in the
// future.
// Owner: settled file reads
#[test]
fn asking_for_a_file_being_saved_gets_an_answer_without_a_wait() {
    let file = File::holding(CUT);
    let started = written(&file.path) - Duration::from_secs(3600);
    clock::on_pause(|_| panic!("it waits"));
    let mut settled = Vec::new();
    for after in [Duration::ZERO, QUIET, QUIET_WITHOUT_MODE] {
        clock::set_now(started + after);
        settled.push(check_settled(&file.path).is_ok());
    }
    assert_eq!(settled, [false, false, true]);
    assert_eq!(read(&file.path).unwrap().as_deref(), Some(CUT));
}
