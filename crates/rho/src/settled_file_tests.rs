use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, SystemTime},
};

use pretty_assertions::assert_eq;

use super::{clock, last_change, read, replace, PATIENCE, QUIET, QUIET_WITHOUT_MODE, STEP};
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
        clock::set_now(last_change(&file.path).unwrap() + age);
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
    let written = last_change(&file.path).unwrap() + Duration::from_secs(1);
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
    assert_eq!(future.read_alone(), (Ok(Some(CUT.into())), QUIET));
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
