//! Reading a settings file that another program may be saving right now.
//!
//! An editor, a shell's `>`, and `std::fs::write` empty a file before they
//! fill it. What rho reads in between can be empty, or cut off and still
//! valid TOML, with every later setting at its default: a permission mode of
//! Bypass, another credential store. So a file that changed since rho last
//! read it counts only once it has stayed the same for [`QUIET`], or
//! [`QUIET_WITHOUT_MODE`] when it lost its permission mode or, in a process
//! that has read no whole text of it, sets none. A file that keeps changing past
//! the wait is an error, never settings.
//!
//! A file unchanged since rho read it costs one read, and so does one whose
//! times say it has stayed the same for long enough. The times are not
//! trusted further than that: a last change in the future counts as just
//! made, and text that lost something since the last read waits [`QUIET`]
//! whatever they say.
//!
//! What this cannot catch: a program that stops for longer than the wait
//! with a file on disk that loads, or whose settings only don't fit together,
//! and a cut-off file whose times wrongly say it is old, unless it lost
//! something since the last read. A process that
//! has not read the file before waits only [`QUIET`] for one that is
//! missing, whose directory tells little about it, and only [`QUIET`] after
//! the last change once it has waited [`QUIET_WITHOUT_MODE`] in all.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use crate::config::{permission_mode_in, FileMode};
use rho_atomic_file::{replace_if_unchanged, ReplaceError, ReplacedAccess, Replacement};

/// How long a file must stay the same. The longest a half-written file was
/// measured to stay as it was, over saves by vim, nano, a shell, Node.js and
/// `std::fs::write` on an idle and on an overloaded machine, was 65 ms.
const QUIET: Duration = Duration::from_millis(250);

/// The quiet time of a file that may not have its stricter permission mode
/// yet, which would leave new sessions in Bypass. A file last written longer
/// ago than this needs only [`QUIET`].
const QUIET_WITHOUT_MODE: Duration = Duration::from_secs(2);

/// How much longer than its quiet time a file that keeps changing is waited
/// for.
const PATIENCE: Duration = Duration::from_secs(2);

/// The coarsest step a file system keeps times in: FAT's.
const COARSE: Duration = Duration::from_secs(2);

/// How often a waiting read looks at the file.
const STEP: Duration = Duration::from_millis(50);

/// The last look at a settings file whose text counted.
struct Settled {
    look: Look,
    /// What the last text that said something of the permission mode said.
    mode: ModeBefore,
}

/// What one look at a file found.
#[derive(Clone)]
struct Look {
    /// `None` when no file is there.
    text: Option<Vec<u8>>,
    /// When it last changed, or, with no file there, its directory did;
    /// `None` when unknown, or it changed during the look.
    changed: Option<Times>,
}

/// What this process knows of the permission mode a file had.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ModeBefore {
    /// Nothing: it has not read this `config.toml` yet, or only texts that
    /// are [`FileMode::Unknown`].
    Unknown,
    /// It was stricter than the default.
    Stricter,
    /// It had none stricter than the default, or is a file that cannot set
    /// one.
    Open,
}

/// The text of the `config.toml` at `path`, or `None` when no file is there,
/// once it is not in the middle of being saved. Blocks up to a few seconds
/// after someone else changed the file, and fails with
/// [`io::ErrorKind::ResourceBusy`] if it is still changing then.
pub fn read(path: &Path) -> io::Result<Option<String>> {
    read_blocking(Reading::start(path, ModeBefore::Unknown)?)
}

/// [`read`], of a file that sets no permission mode, as a client's settings or
/// an `AGENTS.md`.
pub fn read_client(path: &Path) -> io::Result<Option<String>> {
    read_blocking(Reading::start(path, ModeBefore::Open)?)
}

fn read_blocking(mut reading: Reading<'_>) -> io::Result<Option<String>> {
    while !reading.settled()? {
        clock::pause(STEP);
        reading.look_again()?;
    }
    reading.finish()
}

/// [`read`], waiting without blocking the thread.
pub async fn read_async(path: &Path) -> io::Result<Option<String>> {
    wait_for_file(path, ModeBefore::Unknown).await
}

/// [`read_client`], waiting without blocking the thread.
pub async fn read_client_async(path: &Path) -> io::Result<Option<String>> {
    wait_for_file(path, ModeBefore::Open).await
}

async fn wait_for_file(path: &Path, unread: ModeBefore) -> io::Result<Option<String>> {
    let mut reading = Reading::start(path, unread)?;
    while !reading.settled()? {
        clock::pause_async(STEP).await;
        reading.look_again()?;
    }
    reading.finish()
}

/// [`read`], if nobody wrote the file since the last one; else `None`, and
/// never waits.
pub fn read_unchanged(path: &Path) -> Option<io::Result<Option<String>>> {
    let reading = match Reading::start(path, ModeBefore::Unknown) {
        Ok(reading) => reading,
        Err(error) => return Some(Err(error)),
    };
    let unchanged = reading.quiet.is_zero();
    unchanged.then(|| text(reading.look.text))
}

/// Refuse a recent save rather than queue up keypresses behind it. An old
/// file that lost text still needs the usual short check of its stability.
pub(crate) fn read_unless_saving(path: &Path) -> io::Result<Option<String>> {
    let reading = Reading::start(path, ModeBefore::Unknown)?;
    if reading.look.age() < reading.quiet {
        return Err(still_saving());
    }
    read_blocking(reading)
}

/// A read under way, which looks at the file every [`STEP`].
struct Reading<'a> {
    path: &'a Path,
    look: Look,
    /// How long the file must stay as `look` has it.
    quiet: Duration,
    mode_before: ModeBefore,
    /// When the first look was done, by [`clock::monotonic`], as the times
    /// below: a pause on a busy machine can take far longer than asked.
    started: Duration,
    /// When `look` had been found.
    found: Duration,
    /// When the last look began.
    checked: Duration,
    /// How long the file had stayed the same before `found`.
    same_before: Duration,
}

impl<'a> Reading<'a> {
    /// `unread` is what is known of a file not read before.
    fn start(path: &'a Path, unread: ModeBefore) -> io::Result<Self> {
        let look = Look::at(path)?;
        let found = clock::monotonic();
        let settled = settled();
        let last = settled.get(&key(path));
        let mut reading = Self {
            path,
            quiet: Duration::ZERO,
            mode_before: last.map_or(unread, |last| last.mode),
            started: found,
            found,
            checked: found,
            same_before: Duration::ZERO,
            look,
        };
        if !last.is_some_and(|last| reading.look.found_the_same_as(&last.look)) {
            reading.quiet = reading.quiet_time();
            // A save of a younger file may be pausing right now, so the short
            // wait begins only here.
            let age = reading.look.age();
            let counts = age >= QUIET || reading.quiet == QUIET_WITHOUT_MODE;
            if counts && !last.is_some_and(|last| reading.lost_some_of(last)) {
                reading.same_before = age;
            }
        }
        Ok(reading)
    }

    fn quiet_time(&self) -> Duration {
        if self.may_miss_its_mode() && self.look.age() < QUIET_WITHOUT_MODE {
            QUIET_WITHOUT_MODE
        } else {
            QUIET
        }
    }

    /// Whether the file may be without a permission mode only because it is
    /// not whole. One that is not there, and was not read before, says
    /// nothing of what it held.
    fn may_miss_its_mode(&self) -> bool {
        let mode = self.look.text.as_deref().map(permission_mode_in);
        match (self.mode_before, mode) {
            (ModeBefore::Open, _)
            | (_, Some(FileMode::Stricter | FileMode::Default))
            | (ModeBefore::Unknown, None) => false,
            (ModeBefore::Stricter, None) | (_, Some(FileMode::Unset | FileMode::Unknown)) => true,
        }
    }

    fn lost_some_of(&self, last: &Settled) -> bool {
        let len = |text: &Option<Vec<u8>>| text.as_ref().map_or(0, Vec::len);
        len(&self.look.text) < len(&last.look.text)
            || (self.mode_before == ModeBefore::Stricter && self.may_miss_its_mode())
    }

    /// Whether the text counts now; an error once the wait is over.
    ///
    /// While the mode is unknown, a read waits for one no longer than
    /// [`QUIET_WITHOUT_MODE`] in all, also when the file changes meanwhile:
    /// after that, [`QUIET`] since the last change is enough.
    fn settled(&self) -> io::Result<bool> {
        let waited = self.checked.saturating_sub(self.started);
        let quiet = if self.mode_before == ModeBefore::Unknown && waited >= QUIET_WITHOUT_MODE {
            QUIET
        } else {
            self.quiet
        };
        let same_for = self.checked.saturating_sub(self.found);
        if self.same_before.saturating_add(same_for) >= quiet {
            return Ok(true);
        }
        if waited >= quiet + PATIENCE {
            return Err(still_saving());
        }
        Ok(false)
    }

    /// Looks at the file again, after a pause.
    fn look_again(&mut self) -> io::Result<()> {
        self.checked = clock::monotonic();
        let next = Look::at(self.path)?;
        if !next.found_the_same_as(&self.look) {
            self.look = next;
            self.found = clock::monotonic();
            self.same_before = Duration::ZERO;
            self.quiet = self.quiet_time();
        }
        Ok(())
    }

    fn finish(self) -> io::Result<Option<String>> {
        remember(self.path, &self.look, self.mode_before);
        text(self.look.text)
    }
}

/// The error of a file that is still changing when the wait ends.
pub(crate) fn still_saving() -> io::Error {
    io::Error::new(
        io::ErrorKind::ResourceBusy,
        "it is still being saved; try again",
    )
}

/// Whether `error`, of loading a settings file, is [`still_saving`].
pub fn is_still_saving(error: &anyhow::Error) -> bool {
    error
        .chain()
        .filter_map(|cause| cause.downcast_ref::<io::Error>())
        .any(|error| error.kind() == io::ErrorKind::ResourceBusy)
}

/// Replaces the settings file `path` with `text` at once, so no reader sees
/// half of it, if it still holds `read`; `None` expects no file there.
/// Reading back what it wrote waits for nothing here.
pub fn replace(path: &Path, read: Option<&str>, text: &str) -> Result<Replacement, ReplaceError> {
    let replaced = replace_if_unchanged(
        path,
        read.map(str::as_bytes),
        text.as_bytes(),
        ReplacedAccess::Private,
    )?;
    if replaced == Replacement::Done {
        let written = Look {
            text: Some(text.as_bytes().to_vec()),
            changed: last_change(path),
        };
        remember(path, &written, ModeBefore::Open);
    }
    Ok(replaced)
}

impl Look {
    fn at(path: &Path) -> io::Result<Self> {
        let before = last_change(path);
        let text = match std::fs::read(path) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let changed = match &text {
            Some(_) => before.filter(|before| last_change(path) == Some(*before)),
            None => directory(path).and_then(|directory| last_change(&directory)),
        };
        Ok(Self { text, changed })
    }

    /// How long ago the file was written, or removed to be written anew, as
    /// far as its times tell; zero when they do not.
    fn age(&self) -> Duration {
        match self.changed {
            Some(changed) => changed.age(clock::now()).unwrap_or_default(),
            None if self.text.is_some() => Duration::ZERO,
            // No directory either.
            None => Duration::MAX,
        }
    }

    /// Whether nobody wrote the file between the looks: a save that empties
    /// it may pass through text it held before. Other files may come and go
    /// in the directory of one that is not there.
    fn found_the_same_as(&self, other: &Self) -> bool {
        self.text == other.text && (self.text.is_none() || self.changed == other.changed)
    }
}

/// The directory the file at `path` is in, past any links, or would be.
fn directory(path: &Path) -> Option<PathBuf> {
    let destination = rho_atomic_file::link_destination(path);
    parent(&destination).map(Path::to_owned)
}

fn parent(path: &Path) -> Option<&Path> {
    path.parent().map(|parent| {
        if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        }
    })
}

/// The times a file system keeps of a file's last change.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Times {
    modified: SystemTime,
    /// Unix's change time, which no program can set; elsewhere `modified`
    /// again.
    changed: SystemTime,
}

impl Times {
    /// How long ago the file last changed; `None` when that is in the
    /// future. A program can set `modified` to any time, so one in the
    /// future does not count. A time in whole seconds may be up to
    /// [`COARSE`] too early.
    fn age(self, now: SystemTime) -> Option<Duration> {
        let last = if self.modified > now {
            self.changed
        } else {
            self.modified.max(self.changed)
        };
        let age = now.duration_since(last).ok()?;
        let whole = last
            .duration_since(SystemTime::UNIX_EPOCH)
            .is_ok_and(|since| since.subsec_nanos() == 0);
        Some(if whole {
            age.saturating_sub(COARSE)
        } else {
            age
        })
    }
}

fn last_change(path: &Path) -> Option<Times> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified = metadata.modified().ok()?;
    #[cfg(unix)]
    let changed = {
        use std::os::unix::fs::MetadataExt;
        SystemTime::UNIX_EPOCH
            + Duration::new(
                u64::try_from(metadata.ctime()).ok()?,
                u32::try_from(metadata.ctime_nsec()).ok()?,
            )
    };
    #[cfg(not(unix))]
    let changed = modified;
    Some(Times { modified, changed })
}

fn text(text: Option<Vec<u8>>) -> io::Result<Option<String>> {
    text.map(String::from_utf8)
        .transpose()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.utf8_error()))
}

/// The one name `path` is remembered by: the daemon and what it runs reach
/// `config.toml` by the paths of a linked home and of the folder itself.
fn key(path: &Path) -> PathBuf {
    parent(path)
        .and_then(|parent| Some(parent.canonicalize().ok()?.join(path.file_name()?)))
        .unwrap_or_else(|| path.to_owned())
}

/// What each settings file held when rho last used it, by its [`key`].
fn settled() -> MutexGuard<'static, HashMap<PathBuf, Settled>> {
    static SETTLED: LazyLock<Mutex<HashMap<PathBuf, Settled>>> = LazyLock::new(Mutex::default);
    SETTLED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes `look` as the last one. The mode stays as known `before` when its
/// text says nothing of it.
fn remember(path: &Path, look: &Look, before: ModeBefore) {
    let mut settled = settled();
    let key = key(path);
    // Every touch of a file passes here, and most find it unchanged.
    if settled
        .get(&key)
        .is_some_and(|last| look.found_the_same_as(&last.look))
    {
        return;
    }
    let mode = match look.text.as_deref().map(permission_mode_in) {
        Some(FileMode::Stricter) => ModeBefore::Stricter,
        Some(FileMode::Default | FileMode::Unset) | None => ModeBefore::Open,
        Some(FileMode::Unknown) => before,
    };
    let look = look.clone();
    settled.insert(key, Settled { look, mode });
}

mod system_clock {
    use std::{
        sync::LazyLock,
        time::{Duration, Instant, SystemTime},
    };

    pub(super) fn now() -> SystemTime {
        SystemTime::now()
    }

    /// The time since some fixed moment, which nobody can set.
    pub(super) fn monotonic() -> Duration {
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        START.elapsed()
    }

    /// Sleeps, letting a runtime worker's other tasks move to another
    /// thread first.
    pub(super) fn pause(step: Duration) {
        rho_daemon_records::in_place(|| std::thread::sleep(step));
    }

    pub(super) async fn pause_async(step: Duration) {
        tokio::time::sleep(step).await;
    }
}

#[cfg(not(any(test, feature = "test-support")))]
use system_clock as clock;

/// A clock a test moves: no pause takes real time, and until it is set every
/// file counts as just changed, however slow the test's machine.
#[cfg(any(test, feature = "test-support"))]
pub mod clock {
    use std::{
        cell::{Cell, RefCell},
        time::{Duration, SystemTime},
    };

    type OnPause = Box<dyn FnMut(Duration)>;

    thread_local! {
        static NOW: RefCell<Option<SystemTime>> = const { RefCell::new(None) };
        static ON_PAUSE: RefCell<Option<OnPause>> = const { RefCell::new(None) };
        static PAUSED: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    }

    // A host test opts in by setting time or installing a pause hook. Merely
    // building with test support must not change time for an application.
    fn controlled() -> bool {
        cfg!(test) || NOW.with_borrow(Option::is_some) || ON_PAUSE.with_borrow(Option::is_some)
    }

    /// Lets `time` pass, as when a pause takes longer than asked.
    pub fn pass(time: Duration) {
        PAUSED.set(PAUSED.get() + time);
    }

    /// The time that passed on this thread: that of its reads' pauses, and
    /// what [`pass`] adds.
    pub fn monotonic() -> Duration {
        if !controlled() {
            return super::system_clock::monotonic();
        }
        PAUSED.get()
    }

    /// The time this thread's reads see from now on.
    pub fn set_now(now: SystemTime) {
        NOW.set(Some(now));
    }

    /// Calls `on_pause` in place of each pause of this thread's reads, with
    /// how long it would take: what another program does meanwhile.
    pub fn on_pause(on_pause: impl FnMut(Duration) + 'static) {
        ON_PAUSE.set(Some(Box::new(on_pause)));
    }

    pub(super) fn now() -> SystemTime {
        if !controlled() {
            return super::system_clock::now();
        }
        NOW.with_borrow(|now| now.unwrap_or(SystemTime::UNIX_EPOCH))
    }

    pub(super) fn pause(step: Duration) {
        if !controlled() {
            return super::system_clock::pause(step);
        }
        pass(step);
        ON_PAUSE.with_borrow_mut(|on_pause| {
            if let Some(on_pause) = on_pause {
                on_pause(step);
            }
        });
    }

    pub(super) async fn pause_async(step: Duration) {
        if !controlled() {
            return super::system_clock::pause_async(step).await;
        }
        pause(step);
        tokio::task::yield_now().await;
    }
}

#[cfg(test)]
#[path = "settled_file_tests.rs"]
mod tests;
